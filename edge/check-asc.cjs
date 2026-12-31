// No Apple, Cloudflare or developer credentials. All Worker egress terminates here.
const assert = require("node:assert/strict");
const {generateKeyPairSync,sign,verify} = require("node:crypto");
const {resolve} = require("node:path");
const {Miniflare,Response,convertV4MiniflareOptions} = require("miniflare");
const host="asc.example.com", id="1234567890", bundleId="org.example.DevKey";
const path="/v1/apps/"+id, url="https://"+host+"/asc"+path;
const apple="https://api.appstoreconnect.apple.com"+path+"?fields%5Bapps%5D=bundleId";
const report={data:{type:"apps",id,attributes:{bundleId}}};
const issuer=generateKeyPairSync("ed25519");
const publicKey=issuer.publicKey.export({format:"jwk"}).x;
const gid="asc-isolated", kid="A1B2C3D4E5", iss="12345678-abcd-4000-8000-000000000001";
const clock=()=>Math.floor(Date.now()/1000);
function token(fields={},key=issuer.privateKey){
  const now=clock();
  const payload={v:1,gid,p:["asc"],aud:url,env:"demo",iat:now-1,exp:now+55,...fields};
  const input="sk1."+Buffer.from(JSON.stringify(payload)).toString("base64url");
  return input+"."+sign(null,Buffer.from(input),key).toString("base64url");
}
const limit=(namespace_id,limit)=>({namespace_id,simple:{limit,period:60}});
let checked=0, forwarded=0;
async function fixture(root,variant,run,trust=publicKey){
  const phone=variant.startsWith("phone-");
  const user=variant==="individual"||variant==="phone-individual";
  const signer=generateKeyPairSync("ec",{namedCurve:"prime256v1"});
  const key=signer.privateKey.export({type:"pkcs8",format:"pem"});
  const who=user?{sub:"user"}:{iss};
  const credential={kid,key,...who};
  if(variant==="mixed")credential.sub="user";
  if(variant==="wrong-sub") {delete credential.iss;credential.sub="app";}
  if(variant==="wrong-issuer")credential.iss="example";
  if(variant==="bad-key")credential.key="not pem";
  const bindings={GATEWAY_HOST:host,ENVIRONMENT:"demo",CATALOG_STATE:"asc-app",
    ASC_APP_ID:id,ASC_BUNDLE_ID:bundleId,ASC_ISSUER_ED25519:trust,
    ASC_PRIVATE_KEY:JSON.stringify(credential)};
  if(phone){bindings.CATALOG_STATE="asc-phone";delete bindings.ASC_ISSUER_ED25519;}
  if(variant==="disabled")bindings.CATALOG_STATE="disabled";
  if(variant==="missing")delete bindings.ASC_PRIVATE_KEY;
  if(variant==="wrong-id")bindings.ASC_APP_ID=id+"/users";
  const build=resolve(root,"build");
  let mode="ok", calls=0, kv, db, bad=false;
  const publish=(revoked=[],env=[],at=Date.now()-50)=>kv.put("revoked",JSON.stringify({at,revoked,environments:env}));
  const mf=new Miniflare(convertV4MiniflareOptions({
    modules:[{type:"ESModule",path:resolve(build,"index.js")},{type:"CompiledWasm",path:resolve(build,"index_bg.wasm")}],
    modulesRoot:build,compatibilityDate:"2026-03-01",cf:false,host:"127.0.0.1",
    bindings,...(phone?{d1Databases:["PHONE_DB"]}:{kvNamespaces:["REVOCATIONS"]}),ratelimits:{
      INGRESS_LIMIT:limit("10791",variant==="ingress"?1:100),ASC_LIMIT:limit("10790",variant==="quota"?1:80)},
    outboundService:async req=>{
      calls++;forwarded++;
      try {
        assert.equal(req.method,"GET");assert.equal(req.url,apple);
        for(const key of ["x-private","cookie","origin","x-api-key","x-forwarded-host"])assert(!req.headers.has(key));
        assert.equal(await req.text(),"");
        const auth=req.headers.get("authorization");
        assert(auth.startsWith("Bearer "));
        const parts=auth.slice(7).split(".");
        assert.equal(parts.length,3);
        const [h,c,s]=parts, decode=x=>JSON.parse(Buffer.from(x,"base64url"));
        assert.deepEqual(decode(h),{alg:"ES256",kid,typ:"JWT"});
        const payload=decode(c),iat=payload.iat;
        assert(Number.isInteger(iat)&&Math.abs(clock()-iat)<10);
        assert.deepEqual(payload,{...who,aud:"appstoreconnect-v1",iat,exp:iat+60,scope:["GET "+path]});
        assert(verify("sha256",Buffer.from(h+"."+c),{key:signer.publicKey,dsaEncoding:"ieee-p1363"},Buffer.from(s,"base64url")));
        const headers={"content-type":"application/json; charset=utf-8","set-cookie":"s=never","x-upstream":"private"};
        const sample=structuredClone(report);
        sample.links={self:auth};
        sample.data.attributes.sku="never-return-sku";
        if(mode==="mismatch")sample.data.attributes.bundleId+=".Other";
        if(mode==="type")sample.data.type="users";
        if(mode==="other-app")sample.data.id+="1";
        if(mode==="mixed-error")sample.errors=[{detail:key}];
        if(mode==="provider")return new Response(auth,{status:403,headers});
        if(mode==="redirect")return new Response(null,{status:302,headers:{location:"https://redirect.invalid"}});
        if(mode==="compressed")headers["content-encoding"]="gzip";
        if(mode==="html")headers["content-type"]="text/html";
        if(mode==="oversize")sample.extra="x".repeat(65536);
        if(mode==="disable-phone")await db.prepare("UPDATE phone_access SET enabled=0").run();
        if(mode==="revoked")await publish([gid]);
        if(mode==="rollback")await publish([],[],Date.now()-60000);
        if(mode==="missing-feed")await kv.delete("revoked");
        if(mode==="expiry")await new Promise(done=>setTimeout(done,2100));
        let body=JSON.stringify(sample);
        if(mode==="duplicate")body=body.replace('"bundleId":','"bundleId":"bad","bundleId":');
        return new Response(body,{headers});
      }catch{bad=true;return new Response("fixture error",{status:500});}
    }
  }));
  try{
    if(phone) db=await mf.getD1Database("PHONE_DB");
    else kv=await mf.getKVNamespace("REVOCATIONS");
    const dispatch=(dest,headers,method="GET")=>mf.dispatchFetch(dest,{method,headers:{"cf-connecting-ip":"192.0.2.1",...headers}});
    async function check(status,expected=0,options={}){
      mode=options.mode||"ok";
      const before=calls;
      const res=await dispatch(options.dest||url,{authorization:"Bearer "+(options.grant??token()),"x-private":"never",...options.headers},options.method);
      const text=await res.text();
      assert(!bad,"unexpected outbound request or invalid Apple JWT");
      assert.equal(res.status,status,[variant,mode,res.status,status].join(" "));
      assert.equal(calls-before,expected);
      assert.equal(res.headers.get("cache-control"),"no-store");
      for(const k of ["location","set-cookie","authorization","x-upstream"])assert(!res.headers.has(k));
      if(status===200)assert.deepEqual(JSON.parse(text),report);
      else if(options.method==="HEAD")assert.equal(text,"");
      else assert(["not found","unavailable","denied"].includes(text));
      checked++;
    }
    if(!phone)await publish();
    await run({mf,db,check,publish,dispatch,setMode:v=>{mode=v},count:()=>calls});
    assert(!bad,"fixture validation failed");
  }finally{await mf.dispose()}
}
async function main(){
  await fixture(".","team",async({check,publish})=>{
    await check(200,1);
    for(const dest of [url+"/builds",url+"9",url+"?fields=all",url.replace(id,"%31"+id.slice(1)),
      url.replace(host,"other.example.com"),"https://"+host+"/asc/v1/users","https://"+host+"/asc/v1/userInvitations"]){
      await check(404,0,{dest});
    }
    for(const method of ["POST","PATCH","DELETE","HEAD"])await check(404,0,{method});
    for(const name of ["x-api-key","x-http-method-override","cookie","origin"])await check(400,0,{headers:{[name]:"x"}});
    for(const field of [{gid:"cg-other"},{p:["openai"]},{p:["asc","openai"]},{aud:[url]},{aud:url+"1"},
        {env:"prod"},{exp:clock()},{exp:clock()+90},{iat:clock()+100}]){
      await check(403,0,{grant:token(field)});
    }
    for(const grant of ["bad",token({},generateKeyPairSync("ed25519").privateKey)])await check(403,0,{grant});
    await publish([gid]);await check(403);
    await publish([],["demo"]);await check(403);
    await publish([],[],Date.now()-125000);await check(503);
    await publish();
    for(const mode of ["provider","mismatch","other-app","type","mixed-error","redirect","compressed","html","duplicate","oversize"])await check(502,1,{mode});
    for(const [mode,status] of [["revoked",403],["rollback",503],["missing-feed",503]]){
      await publish();await check(status,1,{mode});
    }
    await publish();await check(403,1,{mode:"expiry",grant:token({exp:clock()+2})});
  });
  await fixture(".","individual",async({check})=>check(200,1));
  for(const mode of ["mixed","wrong-sub","wrong-issuer","bad-key","missing","disabled","wrong-id"]){
    await fixture(".",mode,async({check})=>check(503));
  }
  for(const mode of ["ingress","quota"])await fixture(".",mode,async({check})=>{
    await check(200,1);await check(429);
  });
  console.log("Verified "+checked+" isolated App Store Connect requests and "+forwarded+" scoped Apple JWTs.");
}
module.exports={fixture,host,id,bundleId,publicKey,token,report,url,apple};
if(require.main===module)main().catch(e=>{console.error(e);process.exitCode=1});
