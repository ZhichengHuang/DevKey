// Isolated account-status service and real gateway. The service callback
// allows controlled loss, stale responses and revocation during a request.
const assert=require("node:assert/strict");
const {sign,randomBytes,createHash,generateKeyPairSync}=require("node:crypto");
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
  // Derive IDs independently using the two enrollment encodings.
  const point=()=>generateKeyPairSync("ec",{namedCurve:"prime256v1"}).publicKey
    .export({type:"spki",format:"der"}).subarray(-65);
  const accountPoint=point(),accountKey=accountPoint.toString("base64");
  const deviceKey=point().toString("base64"),replacement=point().toString("base64");
  const owner=createHash("sha256").update("devkey.account.v1\0"+site+"\0")
    .update(accountPoint).digest("base64url");
  const device=createHash("sha256").update(["devkey.cloud.client.v1",site,deviceKey].join("\0")).digest("base64url");
  const privateFields=[owner,device,accountKey,deviceKey,replacement];
  const gemini=provider==="gemini",anthropic=provider==="anthropic",eleven=provider==="elevenlabs";
  const aud="https://"+host+"/"+provider+(provider==="fish"?"/model":gemini?"/v1beta/models":provider==="ark"?"/api/v3/models":"/v1/models");
  const prefix=gemini?"models/":provider==="openrouter"?"org/":"";
  const upstream={xai:"https://api.x.ai/v1/models",deepseek:"https://api.deepseek.com/v1/models",
    fish:"https://api.fish.audio/model",ark:"https://ark.cn-beijing.volces.com/api/v3/models",elevenlabs:"https://api.elevenlabs.io/v1/models",openrouter:"https://openrouter.ai/api/v1/models",gemini:"https://generativelanguage.googleapis.com/v1beta/models",
    openai:"https://api.openai.com/v1/models",anthropic:"https://api.anthropic.com/v1/models"}[provider];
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
  let action,interrupt,replay,accepted;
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
    assert(privateFields.every(field=>!body.includes(field)));
    assert.equal(payload.resource,resource);
    const headers={"content-type":"application/json"};
    if(action==="wrong-site")payload.resource=rand();
    if(action==="down")return new Response("failure",{status:503});
    if(action==="replay")return new Response(null,{status:204,headers:replay});
    if(action==="echo")return new Response(null,{status:204,headers:{"cache-control":"no-store","x-devkey-active":payload.nonce}});
    if(action==="redirect")return new Response(null,{status:307,headers:{location:"https://external.invalid/"}});
    if(action==="slow")await new Promise(r=>setTimeout(r,2650));
    const res=await status.dispatchFetch(req.url,{method:"POST",headers,body:JSON.stringify(payload)});
    assert(privateFields.every(field=>!JSON.stringify([...res.headers]).includes(field)));
    if(res.status!==204)assert(!res.headers.has("x-devkey-active"));
    if(res.status===204&&!replay){
      accepted={url:req.url,body:JSON.stringify(payload)};
      replay=Object.fromEntries(res.headers);
    }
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
        const h=req.headers,key=bindings[slot];
        assert.equal(req.method,"GET");
        assert.equal(h.get("authorization"),gemini||anthropic||eleven?null:"Bearer "+key);
        assert.equal(h.get("x-api-key"),anthropic?key:null);
        assert.equal(h.get("x-goog-api-key"),gemini?key:null);
        assert.equal(h.get("xi-api-key"),eleven?key:null);
        assert.equal(h.get("anthropic-version"),anthropic?"2023-06-01":null);
        assert(!h.has("x-private")&&!JSON.stringify([...h]).includes("sk1."));
        const id=prefix+(action==="key"?key:"test-model");
        const page=provider==="fish"?{items:[
          {_id:id,visibility:"public",samples:[{audio:key}],author:{_id:key}},
          {_id:"hidden",visibility:"private"},{_id:"shared",visibility:"unlist"}
        ]}:eleven?[{model_id:id,description:key}]:gemini?{models:[{name:id,extra:key}],nextPageToken:key}:{data:[{id,extra:key}]};
        const body=action==="malformed"?{data:[["test-model"]]}:page;
        return new Response(JSON.stringify(body),{headers:{"content-type":"application/json","x-extra":key}});
      }
    });
  }
  const edge=launch();
  try{
    const health="https://"+host+"/healthz";
    const before=[checks,forwards];
    async function probe(code,extra={},path=health,method="GET",server=edge) {
      const r=await server.dispatchFetch(path,{method,headers:{"cf-connecting-ip":"192.0.2.74",...extra}});
      assert.equal(r.status,code);
      assert.equal(r.headers.get("cache-control"),"no-store");
      if(code===200) assert.deepEqual(await r.json(),{service:"devkey-gateway",version:1});
      else assert(!(await r.text()).includes("synthetic"));
      assert.deepEqual([checks,forwards],before);
    }
    await probe(200);
    for(const name of ["authorization","x-api-key","cookie","origin","x-goog-api-key","xi-api-key"])
      await probe(400,{[name]:"synthetic"});
    await probe(404,{},health+"?query");
    await probe(404,{},health+"/");
    await probe(404,{},health,"POST");
    await probe(404,{},"https://other.example.org/healthz");
    if(provider==="openai"&&!registry){
      for(const [vars,code] of [[{POOL_ORIGIN:"prod"},404],[{CATALOG_STATE:"disabled"},503]]){
        const alt=launch(vars);
        try{await probe(code,{},health,"GET",alt)}finally{await alt.dispose()}
      }
    }
    const db=await status.getD1Database("ACCOUNT_DB");
    const sql=(q,...args)=>db.prepare(q).bind(...args).run();
    // Minimal fixture. The kit also runs the issuer against all real migrations.
    for(const table of [
      "accounts(id,public_key,disabled)","devices(owner,device,public_key,revoked)",
      "sessions(session_hash,owner,issued,expires,revoked)",
      "catalog_grants(owner,device,ticket,resource,issued,expires,state,approval_session,approved_until)"
    ])await sql("CREATE TABLE "+table);
    const iat=now()-1,exp=iat+60;
    await sql("INSERT INTO accounts VALUES (?,?,0)",owner,accountKey);
    await sql("INSERT INTO devices VALUES (?,?,?,0)",owner,device,deviceKey);
    await sql("INSERT INTO sessions VALUES (?,?,?,?,0)",session,owner,iat-5,exp+20);
    await sql("INSERT INTO catalog_grants VALUES (?,?,?,?,?,?,'collected',?,?)",owner,device,ticket,resource,iat-4,iat+176,session,exp);
    if(registry){
      const pool=await edge.getD1Database("POOL_DB");
      for(const statement of readFileSync("pool-migrations/0001_pool.sql","utf8").split("-- statement"))await pool.prepare(statement).run();
      const scope=digest(["devkey.pool-registry.v1",host,"demo",provider,"test",issuer,poolSigner,false,deployed].join("\n"));
      await pool.prepare("INSERT INTO pool_history VALUES (?,?,?,'initial',?)").bind(stamp,scope,digest(document),Buffer.from(document).toString("base64url")).run();
    }else await (await edge.getKVNamespace("POOL_STORE")).put("pools",document);
    async function check(expected,n=0,change={},endpoint=edge,suffix="",extra={}){
      const claims={v:1,gid:"cg-"+ticket,iat,exp,p:[provider],env:"demo",aud,...change};
      const head="sk1."+encode(claims);
      const token=head+"."+sign(null,Buffer.from(head),auth.privateKey).toString("base64url");
      const before=seen.length,prior=checks;
      const reply=await endpoint.dispatchFetch(aud+suffix,{headers:{"x-private":"hidden",...extra,"cf-connecting-ip":"192.0.2.3",authorization:"Bearer "+token}});
      const body=await reply.text();
      assert(privateFields.every(field=>!body.includes(field)&&!JSON.stringify([...reply.headers]).includes(field)));
      assert.equal(reply.status,expected,[provider,registry,action,requests,checks,body.slice(0,30)].join("/"));
      assert.equal(seen.length-before,n);
      if(n)assert.equal(seen.at(-1),upstream);
      assert(!reply.headers.has("x-extra"));
      if(expected===200){
        assert.equal(checks-prior,3);
        assert.deepEqual(JSON.parse(body),{data:[{id:prefix+"test-model"}]});
      }else assert(!/test-model|synthetic|sk1\.|SELECT|ticket/.test(body));
      requests++;
    }
    await check(503); // missing index
    await sql(readFileSync("account-ticket.sql","utf8"));
    await check(200,1);
    // Repeat a valid internal status query with an extraneous vendor key.
    // These direct refusal probes are separate from the gateway checks.
    for(const name of ["xi-api-key","x-goog-api-key","x-browser-use-api-key","api-key"]){
      const denied=await status.dispatchFetch(accepted.url,{method:"POST",
        headers:{"content-type":"application/json",[name]:"synthetic"},body:accepted.body});
      assert.equal(denied.status,403);
      assert(!denied.headers.has("x-devkey-active"));
      assert(!(await denied.text()).includes("synthetic"));
    }
    for(const change of [{p:[provider,"another"]},{aud:[aud]},{exp:exp+1},{gid:"cg-short"},{env:"other"}]){
      const before=checks;
      await check(403,0,change);
      assert.equal(checks,before);
    }
    if(extended){
      const prior=checks;
      await check(403,0,{p:["openai"]});
      await check(403,0,{aud:"https://"+host+"/openai/v1/models"});
      await check(404,0,{},edge,"?key=fake");
      await check(400,0,{},edge,"",{"x-goog-api-key":"fake"});
      assert.equal(checks,prior);
      for(action of ["key","malformed"])await check(502,1);
      action=null;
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
      // Simulate a mismatched restore both in flight and before admission.
      ["accounts","public_key",accountKey,replacement],["devices","public_key",deviceKey,replacement],
      ["sessions","owner",owner,rand()],["catalog_grants","state","collected","denied"],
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
const extended=process.argv[2]==="--providers";
assert(process.argv.length===(extended?3:2));
(async()=>{
  const providers=extended?["deepseek","xai","openrouter","gemini","elevenlabs","ark","fish"]:["openai","anthropic"];
  for(const p of providers)for(const registry of [false,true])await run(p,registry);
  console.log("Verified "+requests+" live account pool requests, "+checks+" private checks and "+forwards+" single forwards.");
})().catch(e=>{console.error(e);process.exitCode=1});
