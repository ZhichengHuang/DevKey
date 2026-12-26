// Run only the original issuer's public deployment view against synthetic
// SQLite rows. No token issuance, authentication, external fetch or real D1.
'use strict';
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { readFileSync, mkdtempSync, rmSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { join, resolve } = require('node:path');
const { DatabaseSync } = require('node:sqlite');
const { buildSync } = require('esbuild');

async function main(root) {
  assert.equal(process.argv.length, 3);
  const revision = '5d4e8054c4bb3d16a0e588d61c81d75d4acb7e45';
  const git = (...args) => execFileSync('git', ['-C', root, ...args], {encoding: 'utf8'}).trim();
  assert.equal(git('rev-parse', 'HEAD'), revision);
  assert.equal(git('status', '--porcelain', '--', 'packages/issuer', 'packages/push-relay/src'), '');
  const dir = mkdtempSync(join(tmpdir(), 'devkey-deploy-'));
  const sqlite = new DatabaseSync(':memory:');
  try {
    const file = join(dir, 'reference.cjs');
    const issuer = resolve(root, 'packages/issuer');
    buildSync({
      stdin: {resolveDir: issuer, contents: `
        export { default as worker, deploysFor } from "./src/index";
        export { ruleHash } from "./src/deploys";
        export { parseCiRules } from "./src/ci";
      `},
      bundle: true, platform: 'node', format: 'cjs', outfile: file,
    });
    Date.now = () => Date.UTC(2026, 11, 13);
    globalThis.fetch = async () => { throw Error('external fetch disabled'); };
    const {worker, deploysFor, ruleHash, parseCiRules} = require(file);
    sqlite.exec(readFileSync(join(issuer, 'migrations/0008_ci_approvals.sql'), 'utf8'));
    const DB = {prepare(query) {
      const statement = sqlite.prepare(query);
      return {bind(...args) { return {
        async first() { return statement.get(...args) ?? null; },
        async run() { return {meta: {changes: statement.run(...args).changes}}; },
      }; }};
    }};
    const id = 'ca-0123456789abcdef01234567';
    const url = 'https://example.org/issuer';
    const page = 'https://review.example.org/team/release';
    for (const haya of [false, true]) {
      const profile = haya
        ? {source:'hayabuild', repository:'forgejo:owner/project', gitServer:'https://git.example.org/team', check:'deploy'}
        : {repository:'owner/project', repositoryId:'1', workflow:'.github/workflows/release.yml'};
      const CI_RULES = JSON.stringify([{...profile, name:'preview', ref:'refs/heads/main',
        approval:'passkey', cloudflare:[{scope:'account', permissions:['Workers Scripts Read']}]}]);
      const [rule] = parseCiRules(CI_RULES);
      const env = {DB, CI_RULES, RP_ID:'example.org', ISSUER_URL:url, BASE_PATH:'/issuer', APPROVERS:'[]'};
      if (haya) env.DEPLOY_APPROVE_URL = page;
      const deploys = await deploysFor(env);
      const replies = [];
      for (const status of ['pending', 'approved', 'used', 'rejected', 'lapsed']) {
        sqlite.exec('DELETE FROM ci_approvals');
        const lapse = status === 'lapsed';
        sqlite.prepare('INSERT INTO ci_approvals (id, rule, rule_hash, repository, ref, sha, workflow, status, created_at, expires_at) VALUES(?,?,?,?,?,?,?,?,?,?)')
          .run(id, rule.name, await ruleHash(rule), rule.repository, rule.ref, 'a'.repeat(40),
               rule.workflow, lapse ? 'pending' : status, Date.UTC(2026,11,12), lapse ? Date.UTC(2026,11,12) : Date.UTC(2099,0,1));
        if (status === 'pending') {
          const row = sqlite.prepare('SELECT * FROM ci_approvals').get();
          assert.equal(deploys.pendingAnswer(row).approveUrl, (haya ? page : url + '/deploy') + '#' + id);
        }
        const response = await worker.fetch(new Request(url + '/ci/approvals/' + id,
          {method:'POST', body:'{}', headers:{'content-type':'application/json'}}), env);
        assert.equal(response.status, 200);
        const data = await response.json();
        assert.equal(data.status, status);
        assert.equal(data.ruleCurrent, true);
        replies.push(data);
      }
      const fixture = haya ? 'hayabuild.json' : 'views.json';
      assert.deepEqual(replies, JSON.parse(readFileSync(join(__dirname, '../devkey/src/deploy', fixture), 'utf8')));
      console.log('Matched ShipKey approval link and five deployment views for ' + rule.source);
    }
  } finally {
    sqlite.close();
    rmSync(dir, {recursive:true, force:true});
  }
}
main(process.argv[2]).catch(error => { console.error(error); process.exitCode = 1; });
