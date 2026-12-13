// Isolated self-hosting rehearsal. Run with trusted local builds. No deployment.
const assert = require("node:assert/strict");
const {execFileSync} = require("node:child_process");
const {generateKeyPairSync, randomUUID, createHash, sign} = require("node:crypto");
const {mkdtempSync, readFileSync, writeFileSync, rmSync} = require("node:fs");
const {tmpdir} = require("node:os");
const {resolve,join} = require("node:path");
const {Miniflare, Response, convertV4MiniflareOptions} = require("miniflare");
const [pkg,bin] = process.argv.slice(2);
assert(pkg && bin, "Expected verified unpacked gateway directory and Rust binary directory");
const build = resolve(pkg,"build");
const host = "catalog.example.com";
const url = "https://"+host+"/v1/phone-models";
const provider = "openai";
const secret = "synthetic_operator_123456";
const keypair = () => generateKeyPairSync("ec",{namedCurve:"P-256"});
const point = k => k.publicKey.export({type:"spki",format:"der"}).subarray(-65);
const hash = data => createHash("sha256").update(data).digest("hex");

function user(project) {
  const home = mkdtempSync(join(tmpdir(),"devkey-catalog-"));
  try {
    const reader = keypair(), signer = keypair();
    const fingerprint = hash(Buffer.concat([Buffer.from("devkey.phone.pair.v1\0"),point(reader),point(signer)]))
      .slice(0,32).match(/.{8}/g).join("-");
    const keys = [reader,signer].map(k=>point(k).toString("base64")).join(".");
    const run = (cmd,args,input="") => execFileSync(resolve(bin,cmd),args,
      {env:{HOME:home},cwd:home,timeout:10000,encoding:"utf8",input});
    run("devkey",["init",project,keys]);
    writeFileSync(join(home,".devkey","model-catalog.json"),JSON.stringify({
      allowExternalRead:true,environment:"demo",providers:[provider],phoneGateway:host
    }),{mode:0o600});
    const json = run("devkey",["catalog-binding"]);
    const {binding,resource} = JSON.parse(json);
    const plan = op => run("devkey-catalog",[op,host,"demo",provider,binding,fingerprint],json+keys+"\n");
    const issue = (target=binding) => {
      const claim = {binding:target,digest:hash(randomUUID()),id:randomUUID(),deadline:Math.floor(Date.now()/1000)+55};
      const message = ["devkey.edge.models.v1",claim.binding,claim.digest,claim.id,claim.deadline,resource].join("\n");
      return {claim,signature:sign("sha256",Buffer.from(message),signer.privateKey).toString("base64")};
    };
    return {stage:plan("stage"),enable:plan("enable"),retire:plan("retire"),binding,issue};
  } finally {
    rmSync(home,{recursive:true,force:true});
  }
}

async function test() {
  const first = user("One"), second = user("Two");
  assert.notEqual(first.binding,second.binding);
  let calls=0;
  const mf = new Miniflare(convertV4MiniflareOptions({
    modules:[{type:"ESModule",path:join(build,"index.js")},{type:"CompiledWasm",path:join(build,"index_bg.wasm")}],
    modulesRoot:build,compatibilityDate:"2026-03-01",cf:false,host:"127.0.0.1",d1Databases:["PHONE_DB"],
    ratelimits:{INGRESS_LIMIT:{namespace_id:"10765",simple:{limit:60,period:60}},
      CATALOG_LIMIT:{namespace_id:"10764",simple:{limit:30,period:60}}},
    bindings:{GATEWAY_HOST:host,CATALOG_STATE:"phone",ENVIRONMENT:"demo",PROVIDER:provider,OPENAI_API_KEY:secret},
    outboundService:async req=>{
      calls++;
      assert.equal(req.url,"https://api.openai.com/v1/models");
      assert.equal(req.method,"GET");
      assert.equal(req.headers.get("authorization"),"Bearer "+secret);
      return new Response(JSON.stringify({data:[{id:"example-model"}]}),{headers:{"content-type":"application/json"}});
    }
  }));
  try {
    const db = await mf.getD1Database("PHONE_DB");
    const sql = readFileSync(resolve(pkg,"migrations/0001_phone.sql"),"utf8").replace(/^--.*$/gm,"");
    for (const stmt of sql.split(";").filter(s=>s.trim())) await db.prepare(stmt).run();
    async function apply(statement,changes=1) {
      assert.equal((await db.prepare(statement).run()).meta.changes,changes);
    }
    async function request(proof,status) {
      const before=calls;
      const r = await mf.dispatchFetch(url,{method:"POST",headers:{"cf-connecting-ip":"192.0.2.1",
        "content-type":"application/json"},body:JSON.stringify(proof)});
      assert.equal(r.status,status);
      assert.equal(calls,before+(status===200?1:0));
      if(status===200) assert.deepEqual(await r.json(),{request_id:proof.claim.id,data:[{id:"example-model"}]});
      else assert(!((await r.text()).includes(secret)));
    }
    await apply(first.stage);
    await apply(second.stage);
    await request(first.issue(),403);
    await apply(first.enable);
    await request(second.issue(),403);
    await request(second.issue(first.binding),403);
    const once=first.issue();
    await request(once,200);
    await apply(second.enable);
    await request(first.issue(second.binding),403);
    await request(second.issue(),200);
    const pending=first.issue();
    await apply(first.retire);
    await apply(first.stage,0);
    await apply(first.enable,0);
    await request(pending,403);
    await request(once,403);
    await request(second.issue(),200);
    await apply(second.retire);
    await request(second.issue(),403);
    assert.equal(calls,3);
    assert.equal(await db.prepare("SELECT count(*) AS n FROM phone_used").first("n"),3);
    console.log("Verified two independent Mac enrollments, cross-key refusal, isolated retirement and three one-shot reads in local D1.");
  } finally {
    await mf.dispose();
  }
}
test().catch(err=>{ console.error(err);process.exitCode=1; });
