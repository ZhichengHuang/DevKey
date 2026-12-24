// Compare the native Rust verifier against the pinned ShipKey route and
// token implementations. All credentials and stores are disposable fixtures.
'use strict';
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');
const { spawnSync } = require('node:child_process');
const { readFileSync, writeFileSync, mkdtempSync, rmSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { join, resolve } = require('node:path');
const { pathToFileURL } = require('node:url');

async function main(root, cli) {
  assert.equal(process.argv.length, 4);
  const base = mkdtempSync(join(tmpdir(), 'devkey-request-'));
  try {
    async function reference(name, expected) {
      const source = readFileSync(join(root, 'packages/gateway/src', name + '.ts'));
      assert.equal(createHash('sha256').update(source).digest('hex'), expected, name);
      // Only configuredRoutes and ruleAllows are used. JWT provider injection
      // is out of scope and must never be reached during a policy comparison.
      const file = join(base, name + '.mts');
      writeFileSync(file, source.toString().replace(
        'import { parseJwtSigning, type JwtSigning } from "./jwt";',
        'function parseJwtSigning() { throw new Error("unexpected jwt"); }'));
      return import(pathToFileURL(file));
    }
    const { ruleAllows, configuredRoutes } = await reference('providers',
      'b729187fa904c9d7613f10edc0219ee152f67b1c2d7f79fd6984d5d2c5f88280');
    const { signGrantToken, verifyGrantToken, parseKeyRules } = await reference('token',
      '4f99f0aeaa53eda384ed981c150853d5575fe828abf5cd660fbb78eda61c4a77');
    const runs = [];
    const audience = 'https://gateway.example';
    for (const origin of ['test','prod']) {
      for (const scoped of [false,true]) {
        const pair = await crypto.subtle.generateKey('Ed25519', true, ['sign','verify']);
        const key = (await crypto.subtle.exportKey('jwk', pair.publicKey)).x;
        const providers = scoped ? ['openai','openai-media'] : ['openai'];
        runs.push({pair, rule: {key, origin, providers, audience, gidPrefix:'cg-', maxSeconds:300}});
      }
    }
    const grantRules = parseKeyRules(runs.map(r => r.rule));
    const restrictions = {
      allow:[{methods:['POST','GET'],path:'/v1/'},{origins:['test'],path:'/beta/'}],
      deny:[{origins:['test'],path:'/v1/images',unless:'openai-media'},
            {path:'/v1/images/private'},{methods:['POST'],origins:['prod'],path:'/v1/admin'}]
    };
    const route = configuredRoutes(JSON.stringify({openai: restrictions})).providers.openai;
    const policy = {issuers:runs.map(r=>({...r.rule,environments:['demo']})),
                    routes:[{provider:'openai',...restrictions}]};
    writeFileSync(join(base,'policy'), JSON.stringify(policy));
    writeFileSync(join(base,'store'), JSON.stringify({at:Date.now(),revoked:[]}));
    function native(token, args, expected) {
      const result = spawnSync(resolve(cli), args, {cwd:base, timeout:5000, encoding:'utf8', input:token});
      assert.equal(result.status, expected ? 0 : 1, args.join(' '));
      assert.equal(result.stdout, expected ? 'allowed ' + expected + '\n' : '');
      assert.equal(result.stderr, expected ? '' : 'denied\n');
    }
    let count = 0, allowed = 0;
    const args = ['policy','store','demo','openai'];
    for (const {pair,rule} of runs) {
      for (const p of [['openai'],['openai','openai-media'],['openai-media']]) {
        const iat = Math.floor(Date.now()/1000);
        const token = await signGrantToken({v:1,gid:'cg-isolated',env:'demo',aud:audience,
                                            iat,exp:iat+240,p},pair.privateKey);
        const grant = await verifyGrantToken(token,grantRules);
        assert.equal(grant.origin,rule.origin);
        for (const [method,path] of [['POST','/v1/images'],['GET','/v1/IMAGES/title'],
            ['POST','/v1/images/private'],['POST','/v1/images-new'],['GET','/v1/models'],
            ['DELETE','/v1/models'],['GET','/V1/models'],['GET','/beta/info'],
            ['POST','/v1/admin'],['GET','/v1/admin']]) {
          const ok = grant.p.includes('openai') && ruleAllows(route,method,path,grant);
          native(token,['--request',...args,method,path],ok && grant.origin);
          count++;
          if (ok) allowed++;
        }
        // The policy must not silently become a pathless token check.
        native(token,args,false);
        native(token,['--request',...args,'POST','/v1/%69mages'],false);
      }
    }
    assert.equal(count,120);
    assert.ok(allowed>0 && allowed<count);
    console.log(`Verified ${count} issuer-bound request decisions against ShipKey 5d4e805 (${allowed} allowed) and 24 strict refusals.`);
  } finally {
    rmSync(base,{recursive:true,force:true});
  }
}

main(...process.argv.slice(2)).catch(e=>{ console.error(e.message);process.exitCode=1; });
