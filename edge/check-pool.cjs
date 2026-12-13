// Isolated Workerd, two in-memory KVs, synthetic keys and no external provider.
const assert=require("node:assert/strict");
const {generateKeyPairSync,createHash,sign,webcrypto}=require("node:crypto");
const {resolve}=require("node:path");
const {Miniflare,Response,convertV4MiniflareOptions}=require("miniflare");
const auth=generateKeyPairSync("ed25519"), signer=generateKeyPairSync("ed25519");
const publicKey=k=>k.publicKey.export({format:"jwk"}).x;
const digest=s=>createHash("sha256").update(s).digest("hex");
const encode=obj=>Buffer.from(JSON.stringify(obj)).toString("base64url");
const now=()=>Math.floor(Date.now()/1000);
let source,checked=0,ranked=0;
async function trusted(root){
  const moduleUrl=js=>"data:text/javascript;base64,"+Buffer.from(js).toString("base64");
  function load(file,hash){
    const bytes=require("node:fs").readFileSync(resolve(root,"packages",file));
    assert.equal(digest(bytes),hash);
    return require("node:module").stripTypeScriptTypes(bytes.toString());
  }
  const token=load("gateway/src/token.ts","4f99f0aeaa53eda384ed981c150853d5575fe828abf5cd660fbb78eda61c4a77");
  const pools=load("gateway/src/pools.ts","b3b57625964795374f2e33815872cf32c2e3a201ea4a868771a5b102a3c3e851");
  const issuer=await import(moduleUrl(load("issuer/src/crypto.ts","65ae1adb1dcbac694259566581fce35da7413d9647dd5cf83333dbc60a930bfb")));
  const signing=await issuer.importSigningKey(auth.privateKey.export({type:"pkcs8",format:"der"}).toString("base64"));
  const key=await webcrypto.subtle.importKey("jwk",signer.privateKey.export({format:"jwk"}),"Ed25519",false,["sign"]);
  return {issuer,signing,key,pools:await import(moduleUrl(pools.replace('"./token"',JSON.stringify(moduleUrl(token)))))};
}
async function envelope(config,at){
  if(source)return source.pools.signPoolDocument(config,source.key,at);
  const doc=encode({v:1,at,pools:config});
  return JSON.stringify({doc,sig:sign(null,Buffer.from("shipkey-pools:v1."+doc),signer.privateKey).toString("base64url")});
}
function score(gid,m){
  const hash=createHash("sha256").update(gid+"\n"+m.id).digest();
  return -(m.weight??1)/Math.log((hash.readUIntBE(0,6)+1)/(2**48+2));
}
async function run(provider,origin,variant){
  const host="pool-"+provider+"-"+origin+".example.com",site="https://"+host,url=site+"/"+provider+"/v1/models";
  const slot=i=>("DEVKEY_"+provider+"_"+origin+"_SLOT_"+i).toUpperCase();
  const secret=i=>"synthetic_"+provider+"_"+origin+"_secret_"+i;
  const members=[
    {id:"billable",kind:"paid"},{id:"later",kind:"credit",creditExpires:"2099-12-31"},
    {id:"soon",kind:"credit",creditExpires:"2098-12-31"},{id:"expired",kind:"credit",creditExpires:"2001-01-01"},
    {id:"paused",kind:"plan",paused:true},{id:"one",kind:"plan"},{id:"two",kind:"plan",weight:2}
  ].map((m,i)=>({...m,secret:slot(i+1)}));
  const config={demo:{provider,origin,members}};
  if(variant==="unrelated")members[1].secret="OPENAI_API_KEY";
  if(variant==="cross")members[0].secret=slot(1).replace("_TEST_","_PROD_");
  if(variant==="wrong-origin")config.demo.origin="prod";
  if(variant==="wrong-provider")config.demo.provider="anthropic";
  const raw=await envelope(config,Date.now()-(variant==="stale"?86400000:1000));
  const bindings={GATEWAY_HOST:host,ENVIRONMENT:"demo",PROVIDER:provider,CATALOG_STATE:"pool-catalog",
    POOL_ORIGIN:origin,POOL_ISSUER_ED25519:publicKey(auth),POOL_SIGNER_ED25519:publicKey(signer),
    POOL_DOCUMENT_SHA256:digest(raw),POOL_ALLOW_PAID:"false",
    ISSUER_ED25519:publicKey(signer),OPENAI_API_KEY:"synthetic_fallback_secret",ANTHROPIC_API_KEY:"synthetic_fallback_secret"};
  for(let n=1;n<=members.length;n++)bindings[slot(n)]=secret(n);
  if(variant==="disabled")bindings.CATALOG_STATE="disabled";
  if(variant==="pin")bindings.POOL_DOCUMENT_SHA256="0".repeat(64);
  if(variant==="signer")bindings.POOL_SIGNER_ED25519=publicKey(generateKeyPairSync("ed25519"));
  if(variant==="same")bindings.POOL_SIGNER_ED25519=publicKey(auth);
  if(variant==="credit" || variant.startsWith("paid") || variant==="invalid"){
    for(const n of [6,7])delete bindings[slot(n)];
  }
  if(variant.startsWith("paid"))for(const n of [2,3])delete bindings[slot(n)];
  if(variant==="paid-on")bindings.POOL_ALLOW_PAID="true";
  if(variant==="invalid")bindings[slot(3)]="invalid";
  let rev,pools,mode="ok";
  const gid="cg-demo-grant";
  const publish=(revoked=[],at=Date.now()-500)=>rev.put("revoked",JSON.stringify({at,revoked}));
  const calls=[];
  const mf=new Miniflare(convertV4MiniflareOptions({
    modules:[{type:"ESModule",path:resolve("build/index.js")},{type:"CompiledWasm",path:resolve("build/index_bg.wasm")}],
    modulesRoot:resolve("build"),compatibilityDate:"2026-03-01",host:"127.0.0.1",cf:false,bindings,
    kvNamespaces:["POOL_STORE","REVOCATIONS"],
    ratelimits:{INGRESS_LIMIT:{namespace_id:"10771",simple:{limit:60,period:60}},
      CATALOG_LIMIT:{namespace_id:"10770",simple:{limit:variant==="limited"?1:60,period:60}}},
    outboundService:async req=>{
      calls.push(req);
      const key=req.headers.get("x-api-key")??req.headers.get("authorization")?.slice(7);
      const headers={"content-type":"application/json","x-secret":key,"set-cookie":"never"};
      if(mode==="revoke")await publish([gid]);
      if(mode==="rollback")await publish([],Date.now()-45000);
      if(mode==="lost")await pools.delete("pools");
      if(mode==="changed")await pools.put("pools",await envelope(config,Date.now()-5000));
      if(mode==="expired")await new Promise(done=>setTimeout(done,2100));
      if(mode==="302")return new Response(null,{status:302,headers:{location:"https://unused.invalid"}});
      if(mode==="429"||mode==="401")return new Response(key,{status:Number(mode)});
      return new Response(JSON.stringify({data:[{id:mode==="echo"?key:"sample",extra:key}],hidden:key}),{headers});
    }
  }));
  try{
    rev=await mf.getKVNamespace("REVOCATIONS");
    pools=await mf.getKVNamespace("POOL_STORE");
    await publish();
    await pools.put("pools",raw);
    async function attempt(status,forward=false,extra={},suffix="",method="GET",otherSigner=false){
      const claims={v:1,env:"demo",gid,p:[provider],aud:url,exp:now()+120,iat:now()-1,...extra};
      const head="sk1."+encode(claims);
      const sk=source&&!otherSigner ?
        await source.issuer.signGatewayToken(source.signing,{...claims,kid:source.signing.kid}) :
        head+"."+sign(null,Buffer.from(head),otherSigner?signer.privateKey:auth.privateKey).toString("base64url");
      const headers={"cf-connecting-ip":"192.0.2.1","x-private":"not-for-provider"};
      if(provider==="openai")headers.authorization="Bearer "+sk;
      else headers["x-api-key"]=sk;
      const before=calls.length;
      const reply=await mf.dispatchFetch(url+suffix,{headers,method});
      const body=await reply.text();
      assert.equal(reply.status,status,[provider,origin,variant,mode,checked].join("/"));
      assert.equal(calls.length-before,Number(forward));
      assert.equal(reply.headers.get("cache-control"),"no-store");
      assert(!reply.headers.has("x-secret")&&!reply.headers.has("set-cookie"));
      assert(!body.includes("synthetic_")&&!body.includes(sk)&&!body.includes("SLOT_"));
      if(status===200)assert.deepEqual(JSON.parse(body),{data:[{id:"sample"}]});
      if(forward){
        const req=calls[before],h=req.headers;
        assert.equal(req.url,"https://api."+provider+".com/v1/models");
        assert.equal(req.method,"GET");
        assert(!h.has("x-private")&&!JSON.stringify([...h]).includes(sk));
        let expected;
        if(source){
          const rankedList=await source.pools.rankMembers("demo",config.demo,claims.gid,s=>!!bindings[s]);
          expected=bindings[rankedList[0].secret];
        }else{
          const best=score(claims.gid,members[5])>score(claims.gid,members[6])?6:7;
          expected=secret(variant==="paid-on"?1:variant==="credit"?3:best);
        }
        assert.equal(h.get("authorization"),provider==="openai"?"Bearer "+expected:null);
        assert.equal(h.get("x-api-key"),provider==="anthropic"?expected:null);
        ranked++;
      }
      checked++;
    }
    if(variant==="limited")await require("./check-window.cjs").sameMinute();
    if(["paid-on","credit","limited"].includes(variant)){
      await attempt(200,true);
      if(variant==="limited")await attempt(429);
      return;
    }
    if(variant!=="normal"){await attempt(503);return}
    for(let i=0;i<12;i++)await attempt(200,true,{gid:"cg-rank-"+i});
    for(const changes of [{aud:site},{env:"other"},{p:["other"]},{exp:now()-1},{origin:"prod"}])await attempt(403,false,changes);
    await attempt(403,false,{},"","GET",true);
    await attempt(404,false,{},"?member=1");
    await attempt(404,false,{},"","POST");
    await publish([gid]);await attempt(403);await publish();
    await pools.delete("pools");await attempt(503);
    await pools.put("pools",raw+" ");await attempt(503);await pools.put("pools",raw);
    for(mode of ["401","429","302","echo"])await attempt(502,true);
    for(mode of ["lost","changed","rollback","revoke"]){
      await attempt(mode==="revoke"?403:503,true);
      await publish();await pools.put("pools",raw);
    }
    if(provider==="openai"&&origin==="test"){
      mode="expired";await attempt(403,true,{exp:now()+2});
    }
  }finally{await mf.dispose()}
}
module.exports={auth,signer,publicKey,digest,encode,now,envelope,async reference(root){return source=await trusted(root)}};
if(require.main===module)
(async()=>{
  if(process.argv[2])source=await trusted(process.argv[2]);
  for(const provider of ["openai","anthropic"])for(const origin of ["test","prod"])await run(provider,origin,"normal");
  for(const v of ["disabled","credit","paid-on","paid-off","invalid","signer","same","pin","stale","cross","unrelated","wrong-origin","wrong-provider","limited"])
    await run("openai","test",v);
  console.log("Verified "+checked+" isolated pool requests and "+ranked+" single forwards"+(source?" against ShipKey 5f0f7d6.":"."));
})().catch(e=>{console.error(e);process.exitCode=1});
