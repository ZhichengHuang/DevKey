// Node 24, trusted pinned ShipKey sources and the locally compiled Rust CLI.
// No provider, credentials, network or configuration files are needed.
const assert=require("node:assert/strict");
const {createHash,webcrypto}=require("node:crypto");
const {readFileSync}=require("node:fs");
const {stripTypeScriptTypes}=require("node:module");
const {spawnSync}=require("node:child_process");
const {resolve}=require("node:path");
const [source,binary,edge]=process.argv.slice(2);
assert(source && binary,"expected trusted ShipKey checkout and devkey-pools binary");
const dir=resolve(source,"packages/gateway/src");
const moduleUrl=code=>"data:text/javascript;base64,"+Buffer.from(code).toString("base64");
function checked(file,hash){
  const bytes=readFileSync(resolve(dir,file));
  assert.equal(createHash("sha256").update(bytes).digest("hex"),hash);
  return stripTypeScriptTypes(bytes.toString());
}
const token=checked("token.ts","4f99f0aeaa53eda384ed981c150853d5575fe828abf5cd660fbb78eda61c4a77");
const pool=checked("pools.ts","b3b57625964795374f2e33815872cf32c2e3a201ea4a868771a5b102a3c3e851");
async function checkWorker(api,key,privateKey,at){
  const {Miniflare,Response,convertV4MiniflareOptions}=require("miniflare");
  const crypto=checkedIssuer();
  const issuer=await import(moduleUrl(crypto));
  const pair=await webcrypto.subtle.generateKey("Ed25519",true,["sign","verify"]);
  const signing=await issuer.importSigningKey(Buffer.from(await webcrypto.subtle.exportKey("pkcs8",pair.privateKey)).toString("base64"));
  const build=resolve(edge,"build");
  const invoke=(mode,provider,origin,envelope,ctx)=>{
    const input=envelope+(ctx?"\n"+JSON.stringify(ctx):"");
    const r=spawnSync(resolve(binary),[mode,key,provider,origin,String(at)],{input,encoding:"utf8",timeout:5000,env:{}});
    assert.equal(r.status,0);
    assert.equal(r.stderr,"");
    assert(!r.stdout.includes("SLOT_"));
    return JSON.parse(r.stdout);
  };
  let forwards=0,pins=0;
  const endpoints={
    openai:"https://api.openai.com/v1/models",anthropic:"https://api.anthropic.com/v1/models",
    xai:"https://api.x.ai/v1/models",deepseek:"https://api.deepseek.com/v1/models",
    fish:"https://api.fish.audio/model",ark:"https://ark.cn-beijing.volces.com/api/v3/models",elevenlabs:"https://api.elevenlabs.io/v1/models",openrouter:"https://openrouter.ai/api/v1/models",gemini:"https://generativelanguage.googleapis.com/v1beta/models"
  };
  for(const provider of Object.keys(endpoints))for(const origin of ["prod","test"]){
    const gemini=provider==="gemini",anthropic=provider==="anthropic",eleven=provider==="elevenlabs";
    const id=gemini?"models/demo":provider==="openrouter"?"org/demo:free":"demo";
    const host="demo-"+provider+"-"+origin+".example.com",url="https://"+host+"/"+provider+(provider==="fish"?"/model":gemini?"/v1beta/models":provider==="ark"?"/api/v3/models":"/v1/models");
    const members=[1,2,3,4].map(n=>({kind:"plan",id:"m-"+n,weight:n,
      secret:("DEVKEY_"+provider+"_"+origin+"_SLOT_"+n).toUpperCase()}));
    const raw=await api.signPoolDocument({lab:{provider,origin,members}},privateKey,at);
    const pin=invoke("pin",provider,origin,raw);
    assert.equal(pin.POOL_DOCUMENT_SHA256,createHash("sha256").update(raw).digest("hex"));
    pins++;
    const bindings={GATEWAY_HOST:host,ENVIRONMENT:"demo",PROVIDER:provider,CATALOG_STATE:"pool-catalog",
      POOL_ORIGIN:origin,POOL_ISSUER_ED25519:signing.x,POOL_SIGNER_ED25519:key,
      POOL_DOCUMENT_SHA256:pin.POOL_DOCUMENT_SHA256,POOL_ALLOW_PAID:"false"};
    const available=[1,2,4], calls=[];
    for(const n of available)bindings[members[n-1].secret]="synthetic_demo_key_"+n;
    const mf=new Miniflare(convertV4MiniflareOptions({
      modules:[{type:"ESModule",path:resolve(build,"index.js")},{type:"CompiledWasm",path:resolve(build,"index_bg.wasm")}],
      modulesRoot:build,compatibilityDate:"2026-03-01",host:"127.0.0.1",cf:false,bindings,
      kvNamespaces:["POOL_STORE","REVOCATIONS"],
      ratelimits:{INGRESS_LIMIT:{namespace_id:"10771",simple:{limit:60,period:60}},
        CATALOG_LIMIT:{namespace_id:"10770",simple:{limit:30,period:60}}},
      outboundService:async req=>{
        calls.push([req.url,req.headers.get("authorization"),req.headers.get("x-api-key"),req.headers.get("x-goog-api-key"),req.headers.get("xi-api-key")]);
        return new Response(JSON.stringify(provider==="fish"?{items:[{_id:id,visibility:"public"}]}:eleven?[{model_id:id}]:gemini?{models:[{name:id}]}:{data:[{id}]}),{headers:{"content-type":"application/json"}});
      }
    }));
    try{
      await (await mf.getKVNamespace("POOL_STORE")).put("pools",raw);
      await (await mf.getKVNamespace("REVOCATIONS")).put("revoked",JSON.stringify({revoked:[],at:Date.now()-500}));
      for(let i=0;i<4;i++){
        const gid="cg-demo-"+i,now=Math.floor(Date.now()/1000);
        const ctx={gid,available,cooling:[]};
        const report=invoke("preview",provider,origin,raw,ctx);
        const ranked=await api.rankMembers("lab",{members},gid,s=>!!bindings[s],at);
        const name=members[report.order[0].position-1].secret;
        assert.equal(name,ranked[0].secret);
        const grant=await issuer.signGatewayToken(signing,{v:1,gid,p:[provider],aud:url,env:"demo",exp:now+90,iat:now-1,kid:signing.kid});
        const reply=await mf.dispatchFetch(url,{headers:{authorization:"Bearer "+grant,"cf-connecting-ip":"192.0.2.1"}});
        assert.equal(reply.status,200);
        assert.deepEqual(await reply.json(),{data:[{id}]});
        assert.deepEqual(calls.splice(0),[[endpoints[provider],gemini||anthropic||eleven?null:"Bearer "+bindings[name],
            anthropic?bindings[name]:null,gemini?bindings[name]:null,eleven?bindings[name]:null]]);
        forwards++;
      }
    }finally{await mf.dispose()}
  }
  assert.equal(pins,18);assert.equal(forwards,72);
  console.log("Verified 18 CLI pins and 72 matching ShipKey, Rust CLI and packaged Worker choices.");
}
function checkedIssuer(){
  const raw=readFileSync(resolve(source,"packages/issuer/src/crypto.ts"));
  assert.equal(createHash("sha256").update(raw).digest("hex"),"65ae1adb1dcbac694259566581fce35da7413d9647dd5cf83333dbc60a930bfb");
  return stripTypeScriptTypes(raw.toString());
}

async function main(){
  const api=await import(moduleUrl(pool.replace('"./token"',JSON.stringify(moduleUrl(token)))));
  const keys=await webcrypto.subtle.generateKey("Ed25519",true,["sign","verify"]);
  const key=Buffer.from(await webcrypto.subtle.exportKey("raw",keys.publicKey)).toString("base64url");
  const config={};
  const at=Date.now()-1000;
  for(const provider of ["openai","anthropic"]){
    for(const origin of ["prod","test"]){
      const name=provider+"-"+origin;
      const members=[
        {kind:"paid"},{kind:"credit",creditExpires:"2099-12-31"},
        {kind:"credit",creditExpires:"2098-12-31"},{kind:"credit"},
        {kind:"plan",weight:0.5},{kind:"plan",weight:2},{kind:"plan"},
        {kind:"credit",creditExpires:"2001-12-31"},{kind:"plan",paused:true}
      ].map((m,i)=>({...m,id:"m-"+i,account:"private-marker",secret:provider.toUpperCase()+"_"+origin.toUpperCase()+"_"+i}));
      config[name]={provider,origin,members};
    }
  }
  const envelope=await api.signPoolDocument(config,keys.privateKey,at);
  const verified=await api.verifyPoolDocument(envelope,[key],["openai","anthropic"]);
  assert.equal(verified.at,at);
  function run(provider,origin,ctx,doc=envelope,minimum=at,denied=false){
    const input=doc+"\n"+(ctx?JSON.stringify(ctx):"");
    const r=spawnSync(resolve(binary),[ctx?"preview":"verify",key,provider,origin,String(minimum)],
      {input,encoding:"utf8",timeout:5000,env:{}});
    assert.equal(r.status,denied?1:0);
    assert(!/private-marker|OPENAI_|ANTHROPIC_|m-[0-9]|demo-/i.test(r.stdout+r.stderr));
    if(denied){assert.equal(r.stdout,"");return}
    assert.equal(r.stderr,"");
    return JSON.parse(r.stdout);
  }
  let runs=0;
  for(const [name,{provider,origin,members}] of Object.entries(config)){
    const report=run(provider,origin);
    assert.deepEqual(report,{provider,origin,at,members:9,paused:1,expired:1});
    const selected=api.poolFor(verified.pools,provider,origin);
    assert.equal(selected.name,name);
    for(let i=0;i<24;i++){
      const gid="demo-"+i;
      const available=members.map((_,n)=>n+1).filter(pos=>(i+pos)%4!==0);
      const cooling=members.map((_,n)=>n+1).filter(pos=>(i*3+pos)%7===0);
      api.resetCooldowns();
      for(const pos of cooling)api.coolDown(name,members[pos-1].id,at+60000);
      const ready=new Set(available.map(pos=>members[pos-1].secret));
      const ranked=await api.rankMembers(name,selected.pool,gid,binding=>ready.has(binding),at);
      const order=ranked.map(m=>({position:members.findIndex(item=>item.id===m.id)+1,kind:m.kind}));
      assert.deepEqual(run(provider,origin,{gid,available,cooling}),{...report,order});
      runs++;
    }
  }
  const cross=structuredClone(config);
  cross["openai-prod"].members[0].secret=cross["openai-test"].members[0].secret;
  assert.throws(()=>api.parsePools(cross));
  run("openai","prod",null,await api.signPoolDocument(cross,keys.privateKey,at),at,true);
  run("openai","test",null,envelope,at+1,true);
  const bad=JSON.parse(envelope);bad.sig=bad.sig.slice(1);
  run("anthropic","prod",null,JSON.stringify(bad),at,true);
  run("anthropic","prod",{gid:"demo-0",available:[0],cooling:[]},envelope,at,true);
  assert.equal(runs,96);
  if(edge)await checkWorker(api,key,keys.privateKey,Date.now()-1000);
  console.log("Verified 4 ShipKey pool scopes, 96 matching member orders and 4 CLI refusals.");
}
main().catch(e=>{console.error(e);process.exitCode=1});
