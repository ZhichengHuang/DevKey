// Isolated account-status service and real gateway. The service callback
// allows controlled loss, stale responses and revocation during a request.
const assert=require("node:assert/strict");
const {sign,randomBytes,createHash}=require("node:crypto");
const {readFileSync}=require("node:fs");
const {resolve}=require("node:path");
const {Miniflare,Response,convertV4MiniflareOptions}=require("miniflare");
const {auth,signer,publicKey,digest,encode,now,envelope}=require("./check-pool.cjs");
const rand=()=>randomBytes(32).toString("base64url");
const limit=namespace_id=>({namespace_id,simple:{limit:60,period:60}});
const build=resolve("build");
const worker=(bindings,extra)=>new Miniflare(convertV4MiniflareOptions({
  modules:[{type:"ESModule",path:resolve(build,"index.js")},{type:"CompiledWasm",path:resolve(build,"index_bg.wasm")}],
  modulesRoot:build,compatibilityDate:"2026-03-01",host:"127.0.0.1",cf:false,bindings,
  outboundService:()=>{throw Error("unexpected outbound request")},...extra
}));
let requests=0,forwards=0,checks=0;
async function run(provider,registry){
  const site="https://accounts.example.org",host="models.example.org";
  const aud="https://"+host+"/"+provider+"/v1/models";
  const issuer=publicKey(auth),poolSigner=publicKey(signer);
  const base={ACCOUNT_SITE:site,GATEWAY_HOST:host,ENVIRONMENT:"demo",PROVIDER:provider,POOL_ISSUER_ED25519:issuer};
  const status=worker({...base,CATALOG_STATE:"grant-status"},{d1Databases:["ACCOUNT_DB"]});
  const deployed=digest("one"),stamp=Date.now()-2000;
  const slot="DEVKEY_"+provider.toUpperCase()+"_TEST_SLOT_1";
  const document=await envelope({demo:{provider,origin:"test",members:[{id:"one",kind:"plan",secret:slot}]}},stamp);
  const bindings={...base,CATALOG_STATE:registry?"account-registry":"account-pool",POOL_ORIGIN:"test",POOL_ALLOW_PAID:"false",
    POOL_SIGNER_ED25519:poolSigner,POOL_DOCUMENT_SHA256:digest(document),[slot]:"synthetic_credential_only",
    POOL_REGISTRY_ID:deployed,POOL_MINIMUM_AT_MS:String(stamp)};
  const ticket=rand(),session=rand(),resource=createHash("sha256")
    .update(["devkey.cloud.catalog.test.v1",site,aud,"demo",issuer].join("\0")).digest("base64url");
  let action,interrupt,replay;
  const nonces=new Set(),seen=[];
  async function service(req){
    checks++;
    assert.equal(req.method,"POST");
    assert.equal(req.url,"https://devkey-status.invalid/v1/check");
    assert(!req.headers.has("authorization")&&!req.headers.has("cookie"));
    const body=await req.text(), payload=JSON.parse(body);
    assert.deepEqual(Object.keys(payload).sort(),["exp","iat","nonce","resource","ticket"]);
    assert(!nonces.has(payload.nonce));nonces.add(payload.nonce);
    assert(!body.includes("sk1.")&&!body.includes(session));
    assert.equal(payload.resource,resource);
    const headers={"content-type":"application/json"};
    if(action==="wrong-site")payload.resource=rand();
    if(action==="down")return new Response("failure",{status:503});
    if(action==="replay")return new Response(null,{status:204,headers:replay});
    if(action==="echo")return new Response(null,{status:204,headers:{"cache-control":"no-store","x-devkey-active":payload.nonce}});
    if(action==="redirect")return new Response(null,{status:307,headers:{location:"https://external.invalid/"}});
    if(action==="slow")await new Promise(r=>setTimeout(r,2650));
    const res=await status.dispatchFetch(req.url,{method:"POST",headers,body:JSON.stringify(payload)});
    if(res.status===204&&!replay)replay=Object.fromEntries(res.headers);
    if(res.status===204&&interrupt&&action==="after-check")await interrupt();
    return new Response(null,{status:res.status,headers:Object.fromEntries(res.headers)});
  }
  function launch(extra={},linked=true){
    return worker({...bindings,...extra},{
      serviceBindings:linked?{GRANT_STATUS:service}:{},
      kvNamespaces:["POOL_STORE","REVOCATIONS"],d1Databases:registry?["POOL_DB"]:[],
      ratelimits:{INGRESS_LIMIT:limit("10821"),CATALOG_LIMIT:limit("10822")},
      outboundService:async req=>{
        forwards++;seen.push(req.url);
        if(interrupt&&action==="during")await interrupt();
        return new Response('{"data":[{"id":"test-model"}]}',{headers:{"content-type":"application/json"}});
      }
    });
  }
  const edge=launch();
  try{
    const db=await status.getD1Database("ACCOUNT_DB");
    const sql=(q,...args)=>db.prepare(q).bind(...args).run();
    // Minimal fixture. The kit also runs the issuer against all real migrations.
    for(const table of [
      "accounts(id,public_key,disabled)","devices(owner,device,public_key,revoked)",
      "sessions(session_hash,owner,issued,expires,revoked)",
      "catalog_grants(owner,device,ticket,resource,issued,expires,state,approval_session,approved_until)"
    ])await sql("CREATE TABLE "+table);
    const iat=now()-1,exp=iat+60;
    await sql("INSERT INTO accounts VALUES ('a','p',0)");
    await sql("INSERT INTO devices VALUES ('a','d','q',0)");
    await sql("INSERT INTO sessions VALUES (?,'a',?,?,0)",session,iat-5,exp+20);
    await sql("INSERT INTO catalog_grants VALUES ('a','d',?,?,?,?,'collected',?,?)",ticket,resource,iat-4,iat+176,session,exp);
    if(registry){
      const pool=await edge.getD1Database("POOL_DB");
      for(const statement of readFileSync("pool-migrations/0001_pool.sql","utf8").split("-- statement"))await pool.prepare(statement).run();
      const scope=digest(["devkey.pool-registry.v1",host,"demo",provider,"test",issuer,poolSigner,false,deployed].join("\n"));
      await pool.prepare("INSERT INTO pool_history VALUES (?,?,?,'initial',?)").bind(stamp,scope,digest(document),Buffer.from(document).toString("base64url")).run();
    }else await (await edge.getKVNamespace("POOL_STORE")).put("pools",document);
    async function check(expected,n=0,change={},endpoint=edge){
      const claims={v:1,gid:"cg-"+ticket,iat,exp,p:[provider],env:"demo",aud,...change};
      const head="sk1."+encode(claims);
      const token=head+"."+sign(null,Buffer.from(head),auth.privateKey).toString("base64url");
      const before=seen.length,prior=checks;
      const reply=await endpoint.dispatchFetch(aud,{headers:{"cf-connecting-ip":"192.0.2.3",authorization:"Bearer "+token}});
      const body=await reply.text();
      assert.equal(reply.status,expected,[provider,registry,action,requests,checks,body.slice(0,30)].join("/"));
      assert.equal(seen.length-before,n);
      if(n)assert.equal(seen.at(-1),"https://api."+provider+".com/v1/models");
      if(expected===200){
        assert.equal(checks-prior,3);
        assert.deepEqual(JSON.parse(body),{data:[{id:"test-model"}]});
      }else assert(!/test-model|synthetic|sk1\.|SELECT|ticket/.test(body));
      requests++;
    }
    await check(503); // missing index
    await sql(readFileSync("account-ticket.sql","utf8"));
    await check(200,1);
    for(const change of [{p:[provider,"another"]},{aud:[aud]},{exp:exp+1},{gid:"cg-short"},{env:"other"}]){
      const before=checks;
      await check(403,0,change);
      assert.equal(checks,before);
    }
    await check(403,0,{gid:"cg-"+rand()});
    await check(403,0,{exp:exp-1});
    for(const mode of ["down","replay","echo","redirect","wrong-site","slow"]){
      action=mode;
      await check(mode==="wrong-site"?403:503);
    }
    action=null;
    await sql("INSERT INTO catalog_grants SELECT * FROM catalog_grants");
    await check(403);
    await sql("DELETE FROM catalog_grants WHERE rowid=2");
    for(const [table,field,valid,inactive] of [
      ["accounts","disabled",0,1],["devices","revoked",0,1],["sessions","revoked",0,1],
      ["sessions","owner","a","b"],["catalog_grants","state","collected","denied"],
      ["catalog_grants","state","collected","approved"],["catalog_grants","resource",resource,rand()]
    ]){
      interrupt=()=>sql("UPDATE "+table+" SET "+field+"=?",inactive);
      action="during";await check(403,1);
      action=null;await check(403);
      await sql("UPDATE "+table+" SET "+field+"=?",valid);
    }
    action="after-check";
    interrupt=()=>sql("UPDATE sessions SET revoked=1");
    await check(403);
    action=null;await sql("UPDATE sessions SET revoked=0");
    await check(200,1);
    for(const [extra,linked] of [[{},false],[{POOL_ALLOW_PAID:"true"},true],[{POOL_ORIGIN:"prod"},true]]){
      const bad=launch(extra,linked);
      try{
        await (await bad.getKVNamespace("REVOCATIONS")).put("revoked",JSON.stringify({at:Date.now()-100,revoked:[]}));
        const before=checks;
        await check(503,0,{},bad);
        assert.equal(checks,before);
      }finally{await bad.dispose()}
    }
    assert.equal((await status.dispatchFetch(aud)).status,404);
  }finally{await edge.dispose();await status.dispose()}
}
(async()=>{
  for(const p of ["openai","anthropic"])for(const registry of [false,true])await run(p,registry);
  console.log("Verified "+requests+" live account pool requests, "+checks+" private checks and "+forwards+" single forwards.");
})().catch(e=>{console.error(e);process.exitCode=1});
