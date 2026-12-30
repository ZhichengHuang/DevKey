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
  return {id: digest("devkey.account.v1", raw), public_key,
    device: digest("devkey.cloud.client.v1", public_key),
    sign: msg => sign("sha256", Buffer.from(msg), pair.privateKey).toString("base64"),
    login() {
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
  function check(u, state, count, rejection, devices=0) {
    const output = run("accounts",["check-account","--local","--expect-" + state],u.id+"\n",rejection);
    if (!rejection) assert.equal(output, "check-account verified. account=" + state +
      " approval=none active_sessions=" + count + " site_key=matched unrevoked_sessions=" +
      count + " unrevoked_devices=" + devices);
  }
  const issuer = generateKeyPairSync("ed25519").publicKey.export({format:"jwk"}).x;
  const gateway = "registry.example.com";
  const resource = createHash("sha256").update(["devkey.cloud.catalog.test.v1",origin,
    "https://" + gateway + "/openai/v1/models","demo",issuer].join("\0")).digest("base64url");
  let a1, a2, b1, fresh;
  const build = resolve(root,"build");
  async function worker(test) {
    const mf = new Miniflare(convertV4MiniflareOptions({
      ...storage(cwd), modulesRoot: build, compatibilityDate: "2026-03-01",
      modules:[{type:"ESModule",path:resolve(build,"index.js")},
        {type:"CompiledWasm",path:resolve(build,"index_bg.wasm")}],
      bindings: {AUDIENCE:origin, REGISTRATION:"approved", GRANT_STATE:"catalog-test",
        GRANT_ENROLLMENT:"invite-test", GRANT_GATEWAY:gateway, GRANT_PROVIDER:"openai",
        GRANT_ENVIRONMENT:"demo", GRANT_PUBLIC_KEY:issuer},
      ratelimits:{GRANT_LIMIT:{namespace_id:"28171",simple:{limit:30,period:60}}, AUTH_LIMIT:{namespace_id:"28170",simple:{limit:30,period:60}}}
    }));
    try {
      const db = await mf.getD1Database("DB");
      async function probe(owner,client,status) {
        const issued = Math.floor(Date.now()/1000)-1, nonce = randomBytes(32).toString("base64url");
        const message = ["devkey.catalog.enrollment.v1","check",owner.id,resource,
          client.device,issued,nonce,""].join("\n");
        const reply = await mf.dispatchFetch(origin+"/v1/grants/enroll", {
          method:"POST", headers:{"content-type":"application/json","cf-connecting-ip":"192.0.2.1"},
          body:JSON.stringify({action:"check",owner:owner.id,device:client.device,
            public_key:client.public_key,resource,issued,nonce,invite:"",authorization:"",
            signature:client.sign(message)})
        });
        assert.equal(reply.status,status);
        if (status === 200) assert.deepEqual(await reply.json(),{device:client.device,nonce,state:"active"});
        else await reply.text();
      }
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
      }, probe);
    } finally { await mf.dispose(); }
  }
  await worker(async db => {
    const migrations = resolve(root,"migrations");
    for (const name of readdirSync(migrations).filter(n=>n.endsWith(".sql")).sort()) {
      const sql = readFileSync(resolve(migrations,name),"utf8").replace(/^--.*$/gm,"");
      for (const statement of sql.trim().split(/\n(?=CREATE )/)) await db.prepare(statement).run();
    }
    await db.prepare("INSERT INTO registration_approvals VALUES(?,unixepoch()-100,unixepoch()-1)")
      .bind(a.id).run();
  });
  const c = user(), d = user();
  function change(action, users, expected) {
    const path = resolve(cwd, "approvals.txt");
    const ids = users.map(u => u.id);
    writeFileSync(path, [`devkey-approvals-v1 ${origin} ${uuid} ${ids.length}`, ...ids, ""].join("\n"),
      {mode:0o600});
    const list = ["--list",path];
    const raw = run("accounts",["plan-"+action,"--local",...list],"");
    assert(ids.every(id => !raw.includes(id)));
    const report = JSON.parse(raw);
    assert.equal(report.ready,true);
    assert.match(report.review,/^[0-9]+\.[a-f0-9]{64}$/);
    assert.deepEqual(report.entries.map(e => e.state),expected);
    const receipt = JSON.parse(run("accounts",[action,"--local","--reviewed",report.review,...list],""));
    assert.equal(receipt.verified,true);
    assert.equal(receipt.count,ids.length);
    assert.equal(receipt.action,action);
  }
  change("approve-list",[a,b,c,d],["expired","absent","absent","absent"]);
  change("cancel-list",[c,d],["pending","pending"]);
  await worker(async (db, call) => {
    assert.equal(await db.prepare("SELECT count(*) AS n FROM registration_approvals").first("n"),2);
    for (const u of [c,d]) await call("session",u.login(),403);
    a1 = a.login(); a2 = a.login(); b1 = b.login();
    for (const [u,s] of [[a,a1],[a,a2],[b,b1]]) {
      await call("session",s,200,u);
      await call("me",s,200,u);
    }
    assert.equal(await db.prepare("SELECT count(*) AS n FROM registration_approvals").first("n"),0);
    console.log("Verified reviewed batch approval, selective cancellation and registration consumption in local D1.");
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
    fresh = a.login();
    await call("session",fresh,200,a);
    await call("me",fresh,200,a);
    assert.equal(await db.prepare("SELECT count(*) FROM sessions WHERE revoked=1").first("count(*)"),2);
  });
  check(a,"enabled",1);
  // A manual client enrolled by two users, plus a second device for A.
  const shared = user(), sibling = user();
  await worker(async (db, call, probe) => {
    for (const [owner,client] of [[a,shared],[a,sibling],[b,shared]]) {
      await db.prepare("INSERT INTO devices VALUES(?,?,?,0)").bind(owner.id,client.device,client.public_key).run();
      await probe(owner,client,200);
    }
  });
  function review(u, clients, action="review-devices") {
    const data = ["devkey-devices-v1 " + origin + " " + uuid + " " + u.id + " " + clients.length,
      ...clients.map(c=>c.device),""].join("\n");
    const raw = run("accounts",[action,"--local"],data);
    for (const value of [u.id,u.public_key,...clients.flatMap(c=>[c.device,c.public_key])]) {
      assert(!raw.includes(value));
    }
    const report = JSON.parse(raw);
    assert(report.matched && report.account==="enabled");
    if (action==="review-text-access") return report.entries;
    assert.equal(report.records,clients.length);
    assert.deepEqual(report.unlisted,{unrevoked:0,revoked:0});
    return report.entries;
  }
  const entries = review(a,[sibling,shared]);
  const pin = entries[1].reviewSha256;
  assert.match(pin,/^[a-f0-9]{64}$/);
  assert.notEqual(pin,entries[0].reviewSha256);
  await worker(async db => {
    const sql = readFileSync(resolve(__dirname,"../../cloud/review-schema.sql"),"utf8").replace(/^--.*$/gm,"");
    for (const statement of sql.trim().split(/\n(?=CREATE )/)) await db.prepare(statement).run();
    for (const [owner,client] of [[a,shared],[a,sibling],[b,shared]]) {
      await db.prepare("INSERT INTO review_access VALUES(?,?,1)").bind(owner.id,client.device).run();
    }
  });
  const paid = () => review(a,[shared,sibling],"review-text-access");
  const [selected,other] = paid();
  assert.equal(selected.textAccess,"enabled");
  assert.match(selected.disableSha256,/^[a-f0-9]{64}$/);
  const stop = (owner,client,err) => run("accounts",["disable-text-access","--local","--reviewed",
    selected.disableSha256],owner.id+"\n"+client.device+"\n",err);
  stop(b,shared,"does not match");
  stop(a,sibling,"does not match");
  assert.equal(stop(a,shared),"disable-text-access verified. textAccess=disabled");
  stop(a,shared,"does not match");
  assert.deepEqual(paid(),[{position:1,registration:"unrevoked",textAccess:"disabled"},other]);
  await worker(async (db,call,probe) => {
    for (const [owner,client,enabled] of [[a,shared,0],[a,sibling,1],[b,shared,1]]) {
      assert.equal(await db.prepare("SELECT enabled FROM review_access WHERE owner=? AND device=?")
        .bind(owner.id,client.device).first("enabled"),enabled);
    }
    await probe(a,shared,200);
    await call("me",fresh,200,a);
  });
  console.log("Verified scoped paid text disable with shared client, sibling device and retained session in local D1.");
  const revoke = (owner,device,err) => run("accounts",["revoke-device","--local","--reviewed",pin],
    owner.id+"\n"+device.device+"\n",err);
  revoke(b,shared,"does not match");
  revoke(a,sibling,"does not match");
  assert.equal(revoke(a,shared),"revoke-device verified. device=revoked");
  revoke(a,shared,"does not match");
  assert.deepEqual(review(a,[shared,sibling]),[{position:1,state:"revoked"},{...entries[0],position:2}]);
  await worker(async (db,call,probe) => {
    await probe(a,shared,403);
    await probe(a,sibling,200);
    await probe(b,shared,200);
    await call("me",fresh,200,a);
    await call("me",b1,200,b);
  });
  console.log("Verified account-scoped device review, pinned revocation and six signed client checks with local D1.");
  // Mismatched site identity must stop both actions without revoking a session.
  await worker(async db => {
    await db.prepare("UPDATE accounts SET public_key=? WHERE id=?").bind(user().public_key,a.id).run();
  });
  for (const action of ["logout-all","disable"]) {
    run("accounts",[action,"--local"],a.id+"\n","key does not match");
  }
  await worker(async (db,call) => {
    await db.prepare("UPDATE accounts SET public_key=? WHERE id=?").bind(a.public_key,a.id).run();
    await call("me",fresh,200,a);
    await db.prepare("INSERT INTO sessions VALUES(?,?,1,901,0)")
      .bind(randomBytes(32).toString("base64url"),a.id).run();
  });
  assert.equal(run("accounts",["disable","--local"],a.id+"\n"),
    "disable verified. account=disabled approval=none active_sessions=0 site_key=matched unrevoked_sessions=0 unrevoked_devices=1");
  check(a,"disabled",0,null,1);
  check(b,"enabled",1,null,1);
  await worker(async (db, call) => {
    assert.equal(await db.prepare("SELECT revoked FROM sessions WHERE owner=? AND expires=901")
      .bind(a.id).first("revoked"),1);
    await call("me",fresh,403);
    await call("session",a.login(),403);
    await call("me",b1,200,b);
    // Deliberately break the binding in this disposable database.
    await db.prepare("UPDATE accounts SET public_key=? WHERE id=?")
      .bind(user().login().proof.public_key,a.id).run();
  });
  check(a,"disabled",0,"key does not match");
  check(b,"enabled",1,null,1);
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
