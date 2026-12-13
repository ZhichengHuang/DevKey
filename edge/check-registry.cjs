// Synthetic credentials, isolated D1 and KV. Optional pinned ShipKey sources and Rust CLI.
const assert=require("node:assert/strict");
const {sign}=require("node:crypto");
const {readFileSync}=require("node:fs");
const {resolve}=require("node:path");
const {spawnSync}=require("node:child_process");
const {Miniflare,Response,convertV4MiniflareOptions}=require("miniflare");
const {auth,signer,publicKey,digest,encode,now,envelope,reference}=require("./check-pool.cjs");
const migration=readFileSync("pool-migrations/0001_pool.sql","utf8").split("-- statement");
let source,requests=0,forwards=0;
async function run(provider,origin,variant){
  const host="registry.example.com",url="https://"+host+"/"+provider+"/v1/models";
  const start=Date.now()-30000;
  const profile={host,environment:"demo",provider,origin,issuer:publicKey(auth),signer:publicKey(signer),
    paid:false,registry:digest("deployment"),minimumAt:start};
  const scope=digest(["devkey.pool-registry.v1",...Object.values(profile).slice(0,-1)].join("\n"));
  const slot=i=>("DEVKEY_"+provider+"_"+origin+"_SLOT_"+i).toUpperCase();
  const key=i=>"synthetic_registry_slot_"+i;
  const bindings={CATALOG_STATE:"pool-registry",GATEWAY_HOST:host,ENVIRONMENT:"demo",PROVIDER:provider,
    POOL_ORIGIN:origin,POOL_ALLOW_PAID:"false",POOL_ISSUER_ED25519:profile.issuer,POOL_SIGNER_ED25519:profile.signer,
    POOL_REGISTRY_ID:profile.registry,POOL_MINIMUM_AT_MS:String(start),[slot(1)]:key(1),[slot(2)]:key(2)};
  if(variant==="floor")bindings.POOL_MINIMUM_AT_MS=String(start+1);
  if(variant==="deployment")bindings.POOL_REGISTRY_ID=digest("another deployment");
  if(variant==="paid")bindings.POOL_ALLOW_PAID="true";
  if(variant==="disabled")bindings.CATALOG_STATE="disabled";
  const calls=[];
  let during;
  const mf=new Miniflare(convertV4MiniflareOptions({
    modules:[{type:"ESModule",path:resolve("build/index.js")},{type:"CompiledWasm",path:resolve("build/index_bg.wasm")}],
    modulesRoot:resolve("build"),compatibilityDate:"2026-03-01",host:"127.0.0.1",cf:false,bindings,
    kvNamespaces:["REVOCATIONS"],d1Databases:variant==="missing"?[]:["POOL_DB"],
    ratelimits:{INGRESS_LIMIT:{namespace_id:"10773",simple:{limit:60,period:60}},
      CATALOG_LIMIT:{namespace_id:"10772",simple:{limit:60,period:60}}},
    outboundService:async req=>{
      calls.push(req);
      if(during)await during();
      return new Response(JSON.stringify({data:[{id:"sample"}]}),{headers:{"content-type":"application/json"}});
    }
  }));
  try{
    const rev=await mf.getKVNamespace("REVOCATIONS");
    const gid="cg-demo-grant";
    const publish=(revoked=[])=>rev.put("revoked",JSON.stringify({at:Date.now()-100,revoked}));
    await publish();
    async function attempt(status,n=0,method="GET",aud=url){
      const claims={v:1,env:"demo",gid,p:[provider],aud,exp:now()+120,iat:now()-1};
      const head="sk1."+encode(claims);
      const token=source?await source.issuer.signGatewayToken(source.signing,{...claims,kid:source.signing.kid}):
        head+"."+sign(null,Buffer.from(head),auth.privateKey).toString("base64url");
      const headers={"cf-connecting-ip":"192.0.2.1",authorization:"Bearer "+token};
      const before=calls.length;
      const res=await mf.dispatchFetch(url,{headers,method});
      const body=await res.text();
      assert.equal(res.status,status,[provider,origin,variant,requests].join("/"));
      assert.equal(res.headers.get("cache-control"),"no-store");
      assert.equal(calls.length-before,Number(n!==0));
      assert(!/synthetic|SLOT_|sk1\.|sample/.test(status===200?"":body));
      if(status===200)assert.deepEqual(JSON.parse(body),{data:[{id:"sample"}]});
      if(n){
        const req=calls[before];
        assert.equal(req.url,"https://api."+provider+".com/v1/models");
        assert.equal(req.headers.get("authorization"),provider==="openai"?"Bearer "+key(n):null);
        assert.equal(req.headers.get("x-api-key"),provider==="anthropic"?key(n):null);
        forwards++;
      }
      requests++;
    }
    if(variant==="missing")return await attempt(503);
    const db=await mf.getD1Database("POOL_DB");
    const execute=sql=>db.prepare(sql).run();
    for(const sql of migration)await execute(sql);
    async function record(delta,n){
      const stamp=start+delta;
      const raw=await envelope({demo:{provider,origin,members:[{id:"plan",kind:"plan",secret:slot(n)}]}},stamp);
      return {stamp,raw,hash:digest(raw),n};
    }
    const insert=(prior,r,s=scope)=>"INSERT INTO pool_history(stamp,scope,digest,prior,payload) VALUES ("+
      r.stamp+",'"+s+"','"+r.hash+"','"+prior+"','"+Buffer.from(r.raw).toString("base64url")+"');";
    function cli(args,data=""){
      const res=spawnSync(process.argv[3],args,{input:JSON.stringify(profile)+"\n"+data,encoding:"utf8"});
      assert.equal(res.status,0,res.stderr);
      return res.stdout.trim();
    }
    function activate(prior,r){
      return process.argv[3]?cli(["activate",scope,prior,r.hash],r.raw):insert(prior,r);
    }
    const first=await record(0,1);
    if(variant!=="normal"){
      if(variant==="timestamp")first.stamp++;
      if(variant==="digest")first.hash=digest("wrong");
      if(variant==="signature"){
        first.raw=JSON.stringify({...JSON.parse(first.raw),sig:"A".repeat(86)});
        first.hash=digest(first.raw);
      }
      await execute(insert("initial",first));
      return await attempt(503);
    }
    if(process.argv[3])assert.equal(cli(["scope"]),scope);
    await attempt(503);
    await assert.rejects(execute(insert("initial",{stamp:start,hash:"",raw:""})));
    await execute(activate("initial",first));
    await attempt(200,1);
    await attempt(404,0,"POST");
    await attempt(403,0,"GET","https://"+host);
    const a=await record(1,2), b=await record(2,1);
    for(const sql of ["DELETE FROM pool_history","UPDATE pool_history SET stamp=stamp+1",
      insert("initial",b),insert(first.hash,{...b,stamp:start-1}),insert(first.hash,{...b,stamp:start}),
      insert(first.hash,{...b,stamp:Date.now()+60000}),insert(first.hash,b,digest("other")),
      insert(first.hash,{...first,stamp:start+1}).replace("INSERT","INSERT OR REPLACE")])
      await assert.rejects(execute(sql));
    const race=await Promise.allSettled([a,b].map(r=>execute(activate(first.hash,r))));
    assert.equal(race.filter(x=>x.status==="fulfilled").length,1);
    const winner=race[0].status==="fulfilled"?a:b;
    await attempt(200,winner.n);
    const next=await record(3,2);
    await assert.rejects(execute(activate(first.hash,next)));
    during=()=>execute(activate(winner.hash,next));
    await attempt(503,winner.n);
    during=undefined;
    await attempt(200,2);
    during=()=>publish([gid]);
    await attempt(403,2);
    await publish();
    const retire=prior=>process.argv[3]?cli(["retire",scope,prior]):
      insert(prior,{stamp:start+4,hash:"",raw:""});
    await assert.rejects(execute(retire(winner.hash)));
    during=()=>execute(retire(next.hash));
    await attempt(503,2);
    during=undefined;
    await attempt(503);
    await assert.rejects(execute(activate(next.hash,await record(5,1))));
    await attempt(503);
    assert.equal((await db.prepare("SELECT COUNT(*) AS total FROM pool_history").first()).total,4);
  }finally{await mf.dispose()}
}
(async()=>{
  if(process.argv[2])source=await reference(process.argv[2]);
  for(const provider of ["openai","anthropic"])for(const origin of ["test","prod"])await run(provider,origin,"normal");
  for(const v of ["missing","disabled","timestamp","signature","digest","paid","floor","deployment"])
    await run("openai","test",v);
  console.log("Verified "+requests+" isolated registry requests and "+forwards+" single forwards.");
})().catch(e=>{console.error(e);process.exitCode=1});
