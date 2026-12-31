// Run the actual scheduled handler against isolated D1 instances. Only local,
// synthetic account rows are used. No signing key or remote endpoint is needed.
const assert = require("node:assert/strict");
const {readFileSync, readdirSync} = require("node:fs");
const {resolve} = require("node:path");
const {Miniflare, convertV4MiniflareOptions} = require("miniflare");

const root = resolve(process.argv[2] || ".");
const cron = "17 * * * *";
async function install(db, file) {
  const sql = readFileSync(file, "utf8").replace(/^--.*$/gm, "");
  for (const statement of sql.trim().split(/\n(?=CREATE )/)) await db.prepare(statement).run();
}

async function check(setting, fault) {
  const catalogOnly = fault === "single" && setting === "expired-catalog";
  const runtime = new Miniflare(convertV4MiniflareOptions({
    modules: [
      {type:"ESModule", path:resolve(root, "build/index.js")},
      {type:"CompiledWasm", path:resolve(root, "build/index_bg.wasm")}
    ],
    modulesRoot: resolve(root, "build"), compatibilityDate:"2026-03-01",
    host:"127.0.0.1", cf:false, d1Databases:["DB"],
    bindings: {...(!catalogOnly && {REVIEW_CLEANUP:"expired-only"}), ...(setting && {HISTORY_CLEANUP:setting})},
    outboundService() { throw Error("unexpected network access"); }
  }));
  try {
    const db = await runtime.getD1Database("DB");
    const worker = await runtime.getWorker();
    const run = sql => db.prepare(sql).run();
    const scalar = sql => db.prepare(sql).first("n");
    // A forged event time must not change any eligibility decision.
    const tick = expr => worker.scheduled({cron:expr, scheduledTime:Date.now()+31*86400000});
    for (const name of readdirSync(resolve(root, "migrations")).sort()) {
      await install(db, resolve(root, "migrations", name));
    }
    await run(`WITH RECURSIVE users(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM users WHERE n<12)
      INSERT INTO accounts(id,public_key,created) SELECT printf('%043d',n),'test-'||n,unixepoch()-900000 FROM users`);
    await run("INSERT INTO devices SELECT id,'device','test',0 FROM accounts LIMIT 1");
    if (!catalogOnly) {
      await install(db, resolve(__dirname, "review-schema.sql"));
      await run("INSERT INTO review_access SELECT owner,device,1 FROM devices");
      await run(`INSERT INTO review_requests(owner,device,ticket,resource,issued,expires,state)
        SELECT owner,device,printf('%043d',1),printf('%043d',2),unixepoch()-181,unixepoch()-1,'pending' FROM devices`);
    }
    const tables = fault === "single" ? [setting.slice(8)] :
      fault === "partial" ? ["catalog"] : ["catalog","paid"];
    for (const queue of tables) {
      await install(db, resolve(__dirname, "history", queue+".sql"));
      await run(`WITH RECURSIVE items(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM items WHERE n<48)
        INSERT INTO decision_${queue}
        SELECT id,n,unixepoch()-CASE WHEN n<=46 THEN 604800+46-n ELSE 90 END,
        'TICKET000001','DEVICE000001',CASE WHEN n%2 THEN 'approved' ELSE 'denied' END FROM accounts,items`);
    }
    const counts = async (remaining, selected=[]) => {
      for (const q of tables) {
        const table = "decision_"+q;
        const expired = selected.includes(q) ? remaining : 552;
        assert.equal(await scalar(`SELECT count(*) AS n FROM ${table}`), expired+24);
        assert.equal(await scalar(`SELECT count(*) AS n FROM ${table} WHERE seq>46`), 24);
        if (expired === 52) {
          assert.equal(await scalar(`SELECT min(seq) AS n FROM ${table}`), 42);
        }
      }
    };
    await tick("18 * * * *");
    await counts(552);
    const pending = () => scalar("SELECT count(*) AS n FROM review_requests");
    if (!catalogOnly) assert.equal(await pending(), 1);
    if (fault === "extra") {
      await run("CREATE TRIGGER unexpected AFTER DELETE ON decision_paid BEGIN DELETE FROM devices; END");
    } else if (fault === "missing") {
      await run("DROP INDEX decision_paid_age");
    } else if (fault === "changed") {
      await run("DROP TRIGGER clear_decision_paid");
      await run("CREATE TRIGGER clear_decision_paid AFTER UPDATE OF disabled ON accounts BEGIN SELECT 1; END");
    }
    const fail = ["partial","extra","missing","changed","invalid"].includes(fault);
    if (fail) {
      const status = await tick(cron).then(r => r.outcome, () => "exception");
      assert.equal(status, "exception", fault);
      await counts(552);
    } else {
      const selected = setting === "expired-both" ? tables : tables.filter(q => setting === "expired-"+q);
      for (const n of [52,0,0]) {
        assert.equal((await tick(cron)).outcome, "ok");
        await counts(n, selected);
      }
    }
    if (!catalogOnly) assert.equal(await pending(), 1);
    assert.equal(await scalar("SELECT count(*) AS n FROM devices"), 1);
    assert.equal(await scalar("SELECT count(*) AS n FROM accounts"), 12);
    // The existing minute job still removes expired paid requests, only.
    assert.equal((await tick("* * * * *")).outcome,"ok");
    if (!catalogOnly) assert.equal(await pending(), 0);
    await counts(0, fail ? [] : tables.filter(q => setting === "expired-both" || setting === "expired-"+q));
  } finally {
    await runtime.dispose();
  }
}

(async () => {
  for (const value of [undefined,"off","expired-catalog","expired-paid","expired-both"]) await check(value);
  for (const value of ["expired-catalog","expired-paid"]) await check(value,"single");
  await check("expired-all","invalid");
  for (const fault of ["partial","extra","missing","changed"]) await check("expired-both",fault);
  console.log("Verified scheduled decision history cleanup, batch limits, schema drift and independent paid expiry in local D1.");
})().catch(e => { console.error(e); process.exitCode = 1; });
