// Real packaged Wasm, synthetic provider replies. Optional pinned ShipKey v1 reference.
const assert=require("node:assert/strict");
const {sign}=require("node:crypto");
const {readFileSync}=require("node:fs");
const {resolve}=require("node:path");
const {Miniflare,Response,convertV4MiniflareOptions}=require("miniflare");
const {auth,signer,publicKey,digest,encode,now,envelope,reference}=require("./check-pool.cjs");
let source,requests=0,forwards=0,comparisons=0;
const wait=ms=>new Promise(resolve=>setTimeout(resolve,ms));
async function run(provider,registry,mode){
  const origin=provider==="openai"?"test":"prod";
  const host="health.example.com",url="https://"+host+"/"+provider+"/v1/models";
  const start=Date.now()-30000;
  const slot=i=>("DEVKEY_"+provider+"_"+origin+"_SLOT_"+i).toUpperCase();
  const key=i=>"synthetic_pool_health_member_"+i;
  const members=Array.from({length:6},(_,i)=>({id:"m"+(i+1),secret:slot(i+1),
    ...(i===0?{kind:"plan"}:i===5?{kind:"paid"}:{kind:"credit",creditExpires:"2099-01-0"+i})}));
  const config={demo:{provider,origin,members}};
  const first=await envelope(config,start);
  const bindings={CATALOG_STATE:registry?"pool-registry":"pool-catalog",GATEWAY_HOST:host,
    ENVIRONMENT:"demo",PROVIDER:provider,POOL_ORIGIN:origin,POOL_ALLOW_PAID:"false",POOL_COOLDOWN:mode,
    POOL_ISSUER_ED25519:publicKey(auth),POOL_SIGNER_ED25519:publicKey(signer)};
  if(registry)Object.assign(bindings,{POOL_REGISTRY_ID:digest("health"),POOL_MINIMUM_AT_MS:String(start)});
  else bindings.POOL_DOCUMENT_SHA256=digest(first);
  for(let i=1;i<=6;i++)bindings[slot(i)]=key(i);
  const calls=[];
  let reply,gate;
  const mf=new Miniflare(convertV4MiniflareOptions({
    modules:[{type:"ESModule",path:resolve("build/index.js")},{type:"CompiledWasm",path:resolve("build/index_bg.wasm")}],
    modulesRoot:resolve("build"),compatibilityDate:"2026-03-01",host:"127.0.0.1",cf:false,bindings,
    kvNamespaces:registry?["REVOCATIONS"]:["REVOCATIONS","POOL_STORE"],d1Databases:registry?["POOL_DB"]:[],
    ratelimits:{INGRESS_LIMIT:{namespace_id:"10773",simple:{limit:60,period:60}},
      CATALOG_LIMIT:{namespace_id:"10772",simple:{limit:60,period:60}}},
    outboundService:async req=>{
      calls.push(req);
      const {status,message,headers}=reply;
      if(gate && status===200){
        const {seen,release}=gate;
        gate=undefined;
        seen.resolve();
        await release.promise;
      }
      return new Response(status===200?'{"data":[{"id":"sample"}]}':"private-diagnostic "+message,
        {status,headers:{"content-type":"application/json","x-private":"internal",...headers}});
    }
  }));
  try{
    const rev=await mf.getKVNamespace("REVOCATIONS");
    const publish=revoked=>rev.put("revoked",JSON.stringify({at:Date.now()-500,revoked}));
    await publish([]);
    source?.pools.resetCooldowns();
    let rotate;
    if(registry){
      const db=await mf.getD1Database("POOL_DB");
      const scope=digest(["devkey.pool-registry.v1",host,"demo",provider,origin,publicKey(auth),publicKey(signer),
        "false",bindings.POOL_REGISTRY_ID].join("\n"));
      for(const sql of readFileSync("pool-migrations/0001_pool.sql","utf8").split("-- statement"))await db.prepare(sql).run();
      const write=(stamp,prior,raw)=>db.prepare("INSERT INTO pool_history(stamp,scope,digest,prior,payload) VALUES (?,?,?,?,?)")
        .bind(stamp,scope,digest(raw),prior,Buffer.from(raw).toString("base64url")).run();
      await write(start,"initial",first);
      rotate=async()=>write(start+1,digest(first),await envelope(config,start+1));
    }else await (await mf.getKVNamespace("POOL_STORE")).put("pools",first);
    async function attempt(n,status=200,message="",headers={},gid="cg-health",expected=n?(status===200?200:502):503,overlap=false){
      const claims={v:1,env:"demo",gid,p:[provider],aud:url,exp:now()+120,iat:now()-1};
      const head="sk1."+encode(claims);
      const token=source?await source.issuer.signGatewayToken(source.signing,{...claims,kid:source.signing.kid}):
        head+"."+sign(null,Buffer.from(head),auth.privateKey).toString("base64url");
      if(source&&mode==="isolate"&&expected!==403){
        const order=await source.pools.rankMembers("demo",config.demo,gid,name=>name!==slot(6));
        assert.equal(order[0]?.secret,n?slot(n):undefined);
        comparisons++;
      }
      reply={status,message,headers};
      const before=calls.length;
      const res=await mf.dispatchFetch(url,{headers:{"cf-connecting-ip":"192.0.2.2",authorization:"Bearer "+token,
        "retry-after":"21600","x-member-id":"m6"}});
      const body=await res.text();
      assert.equal(res.status,expected,[provider,registry,mode,requests].join("/"));
      assert.equal(res.headers.get("cache-control"),"no-store");
      assert(!res.headers.has("retry-after")&&!res.headers.has("x-private"));
      assert(!/private-diagnostic|synthetic|SLOT_|sk1\./.test(body));
      if(expected===200)assert.deepEqual(JSON.parse(body),{data:[{id:"sample"}]});
      else assert(!body.includes("sample"));
      assert.equal(calls.length-before,Number(n!==0)+Number(overlap));
      if(n){
        const req=calls[before],h=req.headers;
        assert.equal(req.url,"https://api."+provider+".com/v1/models");
        assert(!h.has("retry-after")&&!h.has("x-member-id"));
        assert.equal(h.get("authorization"),provider==="openai"?"Bearer "+key(n):null);
        assert.equal(h.get("x-api-key"),provider==="anthropic"?key(n):null);
        if(source&&mode==="isolate"){
          const verdict=source.pools.readVerdict(status,new Headers(headers),message);
          if(verdict.kind!=="ok")source.pools.coolDown("demo","m"+n,Date.now()+1000*verdict.seconds);
        }
        forwards++;
      }
      requests++;
    }
    if(mode==="invalid")return await attempt(0);
    if(mode==="off"){await attempt(1,401);return await attempt(1);}
    await attempt(1);
    await attempt(1,403,"permission denied");
    await attempt(1,503,"out of credits");
    await attempt(1,429,"slow down",{"retry-after":"2"});
    await attempt(2,200,"",{},"cg-other");
    await publish(["cg-health"]);
    await attempt(0,200,"",{},"cg-health",403);
    await publish([]);
    await wait(2100);
    await attempt(1);
    await attempt(1,401);
    await attempt(2,402);
    await attempt(3,400,"Credit balance is too low");
    await attempt(4,403,"Insufficient Balance");
    await attempt(5,429,"insufficient_quota",{"retry-after":"1"});
    await wait(1100);
    await attempt(0);
    if(registry){
      await rotate();
      source?.pools.resetCooldowns();
      await attempt(1);
      // A simultaneous refusal cools the very slot whose successful
      // response is still in flight. That response must be withheld.
      const seen=Promise.withResolvers(),release=Promise.withResolvers();
      gate={seen,release};
      const pending=attempt(1,200,"",{},"cg-slow",503,true);
      const timer=setTimeout(()=>seen.reject(new Error("concurrent dispatch timed out")),5000);
      try{
        await Promise.race([seen.promise,pending]);
        await attempt(1,401);
      }finally{clearTimeout(timer);release.resolve();await pending;}
      await attempt(2);
    }
  }finally{await mf.dispose()}
}
(async()=>{
  if(process.argv[2])source=await reference(process.argv[2]);
  for(const registry of [false,true]){
    for(const provider of ["openai","anthropic"])await run(provider,registry,"isolate");
    for(const mode of ["invalid","off"])await run("openai",registry,mode);
  }
  console.log("Verified "+requests+" isolated cooldown requests and "+forwards+" single forwards.");
  if(source)console.log("Verified "+comparisons+" matching ShipKey health choices after excluding paid slots.");
})().catch(e=>{console.error(e);process.exitCode=1});
