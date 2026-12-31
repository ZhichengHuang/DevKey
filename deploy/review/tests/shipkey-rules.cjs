// Optional cross-check with a clean, trusted checkout. No live KV, token or Cloudflare requests.
'use strict';
const assert = require('node:assert/strict');
const {execFileSync, spawnSync} = require('node:child_process');
const {createHash} = require('node:crypto');
const {mkdtempSync, rmSync, writeFileSync} = require('node:fs');
const {tmpdir} = require('node:os');
const {join, resolve} = require('node:path');
const {buildSync} = require('esbuild');

async function check(root, tool, scratch) {
  const git = (...args) => execFileSync('git', ['-C', root, ...args], {encoding: 'utf8'}).trim();
  assert.equal(git('rev-parse', 'HEAD'), 'b4feafbdbfd12dae6bea7d4a829f1b000541f70b');
  assert.equal(git('status', '--porcelain', '--', 'packages'), '');
  const file = join(scratch, 'reference.cjs');
  buildSync({
    stdin: {resolveDir: root, contents: `
      export {parseDeploySpec, deployEntries, signDeployRules} from "./packages/provisioner/src/deploy";
      export {provisionedRule, verifyDeployRules} from "./packages/issuer/src/provisioned";
    `},
    bundle: true, platform: 'node', format: 'cjs', outfile: file,
  });
  globalThis.fetch = async () => {throw Error('network disabled');};
  const upstream = require(file);
  const pair = await crypto.subtle.generateKey('Ed25519', false, ['sign','verify']);
  const key = Buffer.from(await crypto.subtle.exportKey('raw', pair.publicKey));
  const pin = join(scratch, 'public');
  const current = join(scratch, 'signed.json');
  writeFileSync(pin, key.toString('base64url')+'\n');
  let total = 0;
  for (const server of ['github.com','git.chekusu.com']) {
    for (let mode = 0; mode < 8; ++mode) {
      const spec = upstream.parseDeploySpec({
        repo: `https://${server}/sample/app`,
        zones: mode & 1 ? ['sample.invalid','second.invalid'] : [],
        databases: mode & 2 ? ['test-db'] : [],
        containers: Boolean(mode & 4),
      }, 'sample');
      const entries = upstream.deployEntries('pr-'+'a'.repeat(20), 'sample', spec, {
        workers: {sample:'a'.repeat(32), 'sample-stage':'b'.repeat(32)},
        zones: {'sample.invalid':'c'.repeat(32), 'second.invalid':'d'.repeat(32)},
      });
      assert.equal(entries.length, 2);
      const envelope = await upstream.signDeployRules(pair, entries, 1700000000000+mode);
      const verified = await upstream.verifyDeployRules(envelope, [key.toString('base64url')]);
      assert.deepEqual(verified.entries, entries);
      writeFileSync(current, envelope);
      const result = spawnSync(tool, ['shipkey-rules',pin,current], {
        cwd:scratch, env:{}, encoding:'utf8', timeout:5000,
      });
      assert.equal(result.status, mode & 6 ? 2 : 0, result.stderr);
      assert.equal(result.stderr, '');
      const out = JSON.parse(result.stdout);
      assert.equal(out.keySha256, createHash('sha256').update(key).digest('hex'));
      assert.equal(out.deploymentAuthorized, false);
      assert.equal(out.livePolicyChecked, false);
      assert.equal(out.current.atMs, verified.at);
      assert.equal(Object.keys(out.current.rules).length, 2);
      for (const entry of entries) {
        const rule = upstream.provisionedRule(entry);
        assert.ok(rule);
        const actual = out.current.rules[rule.name];
        for (const field of ['gitServer','repository','ref','check','cloudflare']) {
          assert.deepEqual(actual[field], rule[field]);
        }
        for (const field of ['source','events','approval','minutes','isolation']) {
          assert.deepEqual(out.provisionedDefaults[field], rule[field]);
        }
        assert.equal(out.current.accountWideWrites.includes(rule.name),
          rule.cloudflare.some(policy => policy.scope==='account'));
        ++total;
      }
    }
  }
  assert.equal(total, 32);
  console.log('Verified 16 signed ShipKey lists and 32 provisioned Cloudflare rules.');
}

assert.equal(process.argv.length,4);
const scratch=mkdtempSync(join(tmpdir(),'devkey-rules-'));
check(resolve(process.argv[2]),resolve(process.argv[3]),scratch)
  .finally(()=>rmSync(scratch,{recursive:true,force:true}));
