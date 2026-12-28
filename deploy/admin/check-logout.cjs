// Use the compiled account Worker and a private local D1. The CLI and Worker
// take turns opening the database. No test key or login proof leaves memory.
const assert = require("node:assert/strict");
const {createHash, generateKeyPairSync, randomBytes, sign} = require("node:crypto");
const {mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync} = require("node:fs");
const {spawnSync} = require("node:child_process");
const {tmpdir} = require("node:os");
const {basename, resolve} = require("node:path");
const {Miniflare, convertV4MiniflareOptions} = require("miniflare");

const origin = "https://devkey-accounts.example.org";
const uuid = "5af7c798-bbdc-4a71-9a11-d3c2e1b81bd2";
const plan = ["example.org", "plan", "--accounts", "demo", "demo-db", uuid, "28170",
  "--registration", "approved"];
const storage = cwd => ({
  host: "127.0.0.1", cf: false, d1Databases: {DB: uuid},
  resourcePersistencePath: resolve(cwd, "plan/accounts/.wrangler/state/v3"),
  outboundService() { throw Error("unexpected outbound request"); }
});

// The offline kit already pins Miniflare. Provide the narrow local execute
// transport there. --wrangler exercises the installed CLI instead.
async function transport(args) {
  if (args.length === 1 && args[0] === "--version") return console.log("4.173.1");
  assert.deepEqual(args.slice(0, -1), ["d1", "execute", "DB", "--local", "--config",
    resolve("plan/accounts/wrangler.toml"), "--json", "--command"]);
  const mf = new Miniflare(convertV4MiniflareOptions({
    ...storage(process.cwd()), modules: true, script: ""
  }));
  try {
    const db = await mf.getD1Database("DB");
    const [{success, results}] = await db.batch([db.prepare(args.at(-1))]);
    console.log(JSON.stringify([{success, results}]));
  } finally { await mf.dispose(); }
}

function user() {
  const pair = generateKeyPairSync("ec", {namedCurve: "prime256v1"});
  const raw = pair.publicKey.export({type: "spki", format: "der"}).subarray(-65);
  const digest = (tag, bytes) => createHash("sha256").update(tag + "\0" + origin + "\0")
    .update(bytes).digest("base64url");
  const public_key = raw.toString("base64");
  return {id: digest("devkey.account.v1", raw), login() {
    const secret = randomBytes(32);
    const session_hash = digest("devkey.session.secret.v1", secret);
    const timestamp = Math.floor(Date.now()/1000);
    const msg = ["devkey.session.v1", origin, "enroll", public_key, session_hash, timestamp].join("\n");
    const signature = sign("sha256", Buffer.from(msg), pair.privateKey).toString("base64");
    return {token: secret.toString("base64url"), proof: {enroll:true, public_key, session_hash, timestamp, signature}};
  }};
}

async function exercise(cwd, root, real) {
  const env = {HOME:cwd, TMPDIR:cwd, PATH:process.env.PATH, WRANGLER_SEND_METRICS:"false"};
  if (!real) {
    writeFileSync(resolve(cwd,"wrangler"), "#!" + process.execPath + "\nrequire(" +
      JSON.stringify(__filename) + ");\n", {mode:0o700});
    env.PATH = cwd;
    env.NODE_PATH = process.env.NODE_PATH;
  }
  function run(name, args, input, rejection) {
    const bin = resolve(process.env.CARGO_TARGET_DIR, "debug", "devkey-" + name);
    const res = spawnSync(bin, [...args, ...plan], {cwd, env, input, encoding:"utf8", timeout:120000});
    if (rejection) {
      assert.equal(res.status, 1);
      assert.equal(res.stdout, "");
      assert(res.stderr.includes(rejection));
      assert(!res.stderr.includes(input.trim()));
      return;
    }
    assert.equal(res.status, 0, "local command failed: " + args[0]);
    return res.stdout.trim();
  }
  run("site", ["prepare"]);
  const a = user(), b = user();
  function check(u, state, count, rejection) {
    const output = run("accounts",["check-account","--local","--expect-" + state],u.id+"\n",rejection);
    if (!rejection) assert.equal(output, "check-account verified. account=" + state +
      " approval=none active_sessions=" + count + " site_key=matched unrevoked_sessions=" +
      count + " unrevoked_devices=0");
  }
  let a1, a2, b1;
  const build = resolve(root,"build");
  async function worker(test) {
    const mf = new Miniflare(convertV4MiniflareOptions({
      ...storage(cwd), modulesRoot: build, compatibilityDate: "2026-03-01",
      modules:[{type:"ESModule",path:resolve(build,"index.js")},
        {type:"CompiledWasm",path:resolve(build,"index_bg.wasm")}],
      bindings: {AUDIENCE:origin, REGISTRATION:"approved"},
      ratelimits:{AUTH_LIMIT:{namespace_id:"28170",simple:{limit:30,period:60}}}
    }));
    try {
      const db = await mf.getD1Database("DB");
      await test(db, async (path, session, status, expected) => {
        const headers = {"content-type":"application/json", "cf-connecting-ip":"192.0.2.1"};
        if (path !== "session") headers.authorization = "Bearer " + session.token;
        const reply = await mf.dispatchFetch(origin + "/v1/" + path, {
          method:"POST", headers, body:JSON.stringify(path === "session" ? session.proof : {})
        });
        assert.equal(reply.status, status, path);
        assert.equal(reply.headers.get("cache-control"), "no-store");
        const body = await reply.text();
        assert(!body.includes(session.token));
        if (expected) assert(JSON.parse(body).account_id === expected.id);
      });
    } finally { await mf.dispose(); }
  }
  await worker(async (db, call) => {
    const migrations = resolve(root,"migrations");
    for (const name of readdirSync(migrations).filter(n=>n.endsWith(".sql")).sort()) {
      const sql = readFileSync(resolve(migrations,name),"utf8").replace(/^--.*$/gm,"");
      for (const statement of sql.trim().split(/\n(?=CREATE )/)) await db.prepare(statement).run();
    }
    for (const u of [a,b]) await db.prepare(
      "INSERT INTO registration_approvals VALUES(?,unixepoch(),unixepoch()+900)").bind(u.id).run();
    a1 = a.login(); a2 = a.login(); b1 = b.login();
    for (const [u,s] of [[a,a1],[a,a2],[b,b1]]) {
      await call("session",s,200,u);
      await call("me",s,200,u);
    }
  });
  check(a,"enabled",2);
  check(a,"disabled",0,"state differs from expectation");
  assert.equal(run("accounts",["logout-all","--local"],a.id+"\n"),
    "logout-all verified. revoked_sessions=2 account=enabled approval=none active_sessions=0");
  await worker(async (db, call) => {
    for (const s of [a1,a2]) {
      await call("me",s,403);
      // Reject even within the signed login window, not just due to expiry.
      assert(Math.abs(Math.floor(Date.now()/1000) - s.proof.timestamp) < 90);
      await call("session",s,403);
    }
    await call("me",b1,200,b);
    const fresh = a.login();
    await call("session",fresh,200,a);
    await call("me",fresh,200,a);
    assert.equal(await db.prepare("SELECT count(*) FROM sessions WHERE revoked=1").first("count(*)"),2);
  });
  check(a,"enabled",1);
  run("accounts",["disable","--local"],a.id+"\n");
  check(a,"disabled",0);
  check(b,"enabled",1);
  await worker(async (db, call) => {
    await call("session",a.login(),403);
    await call("me",b1,200,b);
    // Deliberately break the binding in this disposable database.
    await db.prepare("UPDATE accounts SET public_key=? WHERE id=?")
      .bind(user().login().proof.public_key,a.id).run();
  });
  check(a,"disabled",0,"key does not match");
  check(b,"enabled",1);
  console.log("Verified single account state, scoped revocation and rejection of a mismatched site key.");
  console.log("Verified admin logout with local D1, rejected old sessions and proofs, preserved other user and fresh login.");
}

async function main() {
  if (basename(process.argv[1]) === "wrangler") return transport(process.argv.slice(2));
  assert(process.argv.length === 3 || (process.argv.length === 4 && process.argv[3] === "--wrangler"));
  const cwd = mkdtempSync(resolve(tmpdir(),"devkey-logout-"));
  try { await exercise(cwd,resolve(process.argv[2]),process.argv.length === 4); }
  finally { rmSync(cwd, {recursive:true, force:true}); }
}
main().catch(error => {
  console.error("Local account logout test failed.", error.code || error.name,
    error.stack?.split("\n").find(s=>s.includes("at ") && s.includes("check-logout.cjs")));
  process.exitCode = 1;
});
