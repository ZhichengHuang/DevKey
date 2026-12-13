// Runs the packaged Wasm with isolated D1. No requests leave workerd.
const assert = require("node:assert/strict");
const {generateKeyPairSync, randomBytes, randomUUID, sign} = require("node:crypto");
const {readFileSync} = require("node:fs");
const {resolve} = require("node:path");
const {Miniflare, Response, convertV4MiniflareOptions} = require("miniflare");
const host = "catalog.example.com";
const url = "https://" + host + "/v1/phone-models";
const hex = () => randomBytes(32).toString("hex");
const now = () => Math.floor(Date.now()/1000);
const pair = () => generateKeyPairSync("ec",{namedCurve:"P-256"});
const approver = key => key.publicKey.export({type:"spki",format:"der"}).subarray(-65).toString("base64");
const data = [{id:"demo-model.v1"}];
let checked = 0;
async function run(provider, fixture) {
  const key = pair(), other = pair();
  const binding = fixture?.registration.binding ?? hex();
  const point = fixture?.registration.approver ?? approver(key);
  const endpoint = "https://api."+provider+".com/v1/models";
  const resource = ["cloud-v1","demo",provider,host,"POST","/v1/phone-models","GET",endpoint,"60s"].join("|");
  function proof(overrides={}, target=resource, signer=key) {
    const claim = {binding,digest:hex(),id:randomUUID(),deadline:now()+54,...overrides};
    const msg = ["devkey.edge.models.v1",claim.binding,claim.digest,claim.id,claim.deadline,target].join("\n");
    return {claim, signature:sign("sha256",Buffer.from(msg),signer.privateKey).toString("base64")};
  }
  const secret = "synthetic_"+provider+"_123456";
  const calls = [];
  let mode = "ok", db;
  const mf = new Miniflare(convertV4MiniflareOptions({
    modules:[{type:"ESModule",path:resolve("build/index.js")},{type:"CompiledWasm",path:resolve("build/index_bg.wasm")}],
    modulesRoot:resolve("build"),compatibilityDate:"2026-03-01",cf:false,host:"127.0.0.1",
    d1Databases:["PHONE_DB"],
    ratelimits:{INGRESS_LIMIT:{namespace_id:"10765",simple:{limit:60,period:60}},
      CATALOG_LIMIT:{namespace_id:"10764",simple:{limit:30,period:60}}},
    bindings:{GATEWAY_HOST:host,CATALOG_STATE:"phone",ENVIRONMENT:"demo",PROVIDER:provider,
      [provider.toUpperCase()+"_API_KEY"]:secret},
    outboundService:async req=>{
      calls.push(req);
      if(mode==="fail") return new Response(secret,{status:401});
      if(mode==="revoke") await db.prepare("DELETE FROM phone_access").run();
      return new Response(JSON.stringify({data,extra:secret}),{headers:{"content-type":"application/json","x-leak":secret}});
    }
  }));
  try {
    db = await mf.getD1Database("PHONE_DB");
    const sql = readFileSync("migrations/0001_phone.sql","utf8").replace(/^--.*$/gm,"");
    for(const s of sql.split(";").filter(s=>s.trim())) await db.prepare(s).run();
    const add = () => db.prepare("INSERT INTO phone_access(binding,approver,resource) VALUES (?,?,?)").bind(binding,point,resource).run();
    const enable = () => db.prepare("UPDATE phone_access SET enabled=1").run();
    async function send(p, headers={}, address=url, method="POST") {
      const r = await mf.dispatchFetch(address,{method,headers:{"cf-connecting-ip":"192.0.2.1","content-type":"application/json",...headers},
        body:method==="GET"?undefined:typeof p==="string"?p:JSON.stringify(p)});
      const text = await r.text();
      assert.equal(r.headers.get("cache-control"),"no-store");
      assert(!r.headers.has("x-leak"));
      assert(!text.includes(secret));
      if(r.status===200) assert.deepEqual(JSON.parse(text),{request_id:p.claim.id,data});
      checked++;
      return r.status;
    }
    const p = fixture?.proof ?? proof();
    if(fixture) assert.equal(fixture.registration.resource,resource);
    assert.equal(await send(p),403);
    await add();
    assert.equal(await send(p),403);
    await enable();
    assert.equal(await send(p,{},url+"?debug=1"),404);
    assert.equal(await send(p,{},"https://"+host+"/"+provider+"/v1/models","GET"),404);
    assert.equal(await send(p,{authorization:"Bearer sk1.invalid"}),400);
    assert.equal(await send(p,{"content-type":"text/plain"}),400);
    assert.equal(await send(" ".repeat(1025)),400);
    assert.equal(await send({...p,extra:true}),403);
    assert.equal(await send({...p,claim:{...p.claim,extra:true}}),403);
    assert.equal(await send(JSON.stringify(p).replace('{"claim":','{"claim":{},"claim":')),403);
    for(const edit of [{binding:hex()},{digest:hex()},{id:randomUUID()},{deadline:p.claim.deadline-1}])
      assert.equal(await send({...p,claim:{...p.claim,...edit}}),403);
    if(!fixture) {
      for(const edit of [{deadline:now()},{deadline:now()+120},{id:"not-a-uuid"},{digest:"x".repeat(64)}])
        assert.equal(await send(proof(edit)),403);
      for(const target of [resource.replace(host,"other.example.com"),resource.replace("demo","prod"),resource.replace("GET","PUT")])
        assert.equal(await send(proof({},target)),403);
      assert.equal(await send(proof({},resource,other)),403);
    }
    assert.equal(calls.length,0);
    const results = await Promise.all([send(p),send(p)]);
    assert.deepEqual(results.sort(),[200,403]);
    assert.equal(await send(p),403);
    assert.equal(calls.length,1);
    assert.equal(calls[0].url,endpoint);
    assert.equal(calls[0].method,"GET");
    assert.equal(calls[0].body,null);
    assert.equal(provider==="openai"?calls[0].headers.get("authorization"):calls[0].headers.get("x-api-key"),
      provider==="openai"?"Bearer "+secret:secret);
    assert(!JSON.stringify([...calls[0].headers]).includes(p.signature));
    if(fixture) return;
    for(mode of ["fail","revoke"]) {
      const next = proof();
      const before = calls.length;
      assert.equal(await send(next),mode==="fail"?502:403);
      if(mode==="revoke"){await add();await enable();}
      assert.equal(await send(next),403);
      assert.equal(calls.length,before+1);
    }
    assert.equal((await db.prepare("SELECT COUNT(*) AS total FROM phone_used").first()).total,3);
  } finally {
    await mf.dispose();
  }
}
(async()=>{
  if(process.argv[2]==="--fixture") {
    await run("openai",JSON.parse(readFileSync(0,"utf8")));
    console.log("Verified Rust phone approval in the unpacked Worker.");
  } else {
    for(const provider of ["openai","anthropic"]) await run(provider);
    console.log("Verified "+checked+" isolated phone gateway requests with P-256 and D1.");
  }
})().catch(e=>{ console.error(e); process.exitCode=1; });
