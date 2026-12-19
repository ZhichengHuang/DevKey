// Run only against trusted local sources. No external JWKS or accounts.
const assert=require("node:assert/strict");
const {stripTypeScriptTypes}=require("node:module");
const {readFileSync,readdirSync}=require("node:fs");
const {resolve,join}=require("node:path");
const {generateKeyPairSync,randomBytes,sign,createHash}=require("node:crypto");
const {Miniflare,convertV4MiniflareOptions}=require("miniflare");
const [source,root]=process.argv.slice(2).map(s=>resolve(s));
const b64=x=>Buffer.from(x).toString("base64url");
const hash=(...parts)=>createHash("sha256").update(parts.join("\0")).digest("base64url");
const uri=text=>"data:text/javascript;base64,"+Buffer.from(text).toString("base64");
function pinned(file,digest){
  const bytes=readFileSync(join(source,"packages/issuer/src",file));
  assert.equal(createHash("sha256").update(bytes).digest("hex"),digest);
  return stripTypeScriptTypes(bytes.toString(),{mode:"transform"});
}
const helpers=pinned("crypto.ts","65ae1adb1dcbac694259566581fce35da7413d9647dd5cf83333dbc60a930bfb");
const wag=pinned("wag.ts","22b5eb87da82593122d8ef74fe03f870a67d31fc590f51db70dd17676f3eec2c");
const site="https://accounts.example.org",issuer="https://platform.example.org";
const scope=site+"/v1/grants/request",endpoint=site+"/oauth/token";
const point=k=>k.publicKey.export({type:"spki",format:"der"}).subarray(-65);
const ec=()=>generateKeyPairSync("ec",{namedCurve:"prime256v1"});
async function run(upstream,alg){
  const platform=alg==="ES256"?ec():generateKeyPairSync("ed25519");
  const ownerPoint=point(ec()),devicePoint=point(ec());
  const owner=createHash("sha256").update("devkey.account.v1\0"+site+"\0").update(ownerPoint).digest("base64url");
  const device=hash("devkey.cloud.client.v1",site,devicePoint.toString("base64"));
  const pool=generateKeyPairSync("ed25519").publicKey.export({format:"jwk"}).x;
  const resource=hash("devkey.cloud.catalog.test.v1",site,"https://gateway.example.org/openai/v1/models","demo",pool);
  const kid="test-key",tenant_id="team-A",sub="project/test";
  const jwk={...platform.publicKey.export({format:"jwk"}),alg,kid,use:"sig"};
  const policy={owner,device,issuer,kid,alg,tenant_id,subject:sub,resource,public_key:alg==="ES256"?b64(point(platform)):jwk.x};
  const mf=new Miniflare(convertV4MiniflareOptions({
    modules:[{type:"ESModule",path:join(root,"build/index.js")},{type:"CompiledWasm",path:join(root,"build/index_bg.wasm")}],
    modulesRoot:join(root,"build"),compatibilityDate:"2026-03-01",host:"127.0.0.1",cf:false,d1Databases:["DB"],
    bindings:{AUDIENCE:site,REGISTRATION:"closed",GRANT_STATE:"catalog-oauth-test",GRANT_GATEWAY:"gateway.example.org",
      GRANT_PROVIDER:"openai",GRANT_ENVIRONMENT:"demo",GRANT_PUBLIC_KEY:pool,GRANT_WAG:JSON.stringify(policy)},
    ratelimits:{GRANT_LIMIT:{namespace_id:"12345",simple:{limit:60,period:60}}},outboundService:()=>{throw Error("No network")}
  }));
  try{
    const db=await mf.getD1Database("DB");
    for(const name of readdirSync(join(root,"migrations")).sort()){
      const sql=readFileSync(join(root,"migrations",name),"utf8").replace(/^--.*$/gm,"");
      for(const s of sql.trim().split(/\n(?=CREATE )/))await db.prepare(s).run();
    }
    const definition=readFileSync(join(__dirname,"../cloud/src/grants/workload.rs"),"utf8");
    const schema=definition.match(/pub const SCHEMA: &str = "(CREATE TABLE catalog_workloads[^"]+)";/)[1];
    await db.prepare(schema).run();
    await db.prepare("INSERT INTO accounts(id,public_key,created) VALUES(?,?,unixepoch())").bind(owner,ownerPoint.toString("base64")).run();
    await db.prepare("INSERT INTO devices(owner,device,public_key) VALUES(?,?,?)").bind(owner,device,devicePoint.toString("base64")).run();
    await db.prepare("CREATE TABLE wag_assertions(registration TEXT,jti TEXT,expires_at INTEGER,PRIMARY KEY(registration,jti))").run();
    await db.prepare("CREATE TABLE wag_agents(env TEXT PRIMARY KEY,registration TEXT,sub TEXT,nickname TEXT,first_seen INTEGER,last_seen INTEGER)").run();
    const jwksUri=issuer+"/keys";
    upstream.resetWagKeys();
    const registrations=upstream.parseWagIssuers([{name:"example",issuer,jwksUri,subjects:[sub],claim:{name:"tenant_id",value:tenant_id}}]);
    const server=new upstream.WagServer({db,registrations,issuer:site,secret:b64(randomBytes(32)),fetchImpl:async url=>{
      assert.equal(url,jwksUri);return Response.json({keys:[jwk]});
    }});
    const meta=await mf.dispatchFetch(site+"/.well-known/oauth-authorization-server");
    assert.equal(meta.status,200);
    const local=await meta.json();
    for(const field of Object.keys(local))assert.deepEqual(local[field],server.metadata()[field]);
    const t=Math.floor(Date.now()/1000);
    let prior;
    for(const [name,expected,patch={}] of [
      ["standard","11"],["replay","00"],["singleton","11",{aud:[endpoint]}],
      ["tenant","00",{tenant_id:"other"}],["subject","00",{sub:"other"}],["issuer","00",{iss:site}],
      ["multi-aud","00",{aud:[endpoint,site]}],["future","00",{iat:t+120}],
      ["expired","00",{iat:t-200,exp:t-120}],["missing-id","00",{jti:""}],
      ["root-audience","10",{aud:site}],["long","10",{exp:t+400}],["nickname","10",{nickname:"job"}],
      ["root-resource","10"],["catalog-resource","01"]
    ]){
      const claims={iss:issuer,sub,tenant_id,aud:endpoint,iat:t-1,exp:t+180,jti:b64(randomBytes(16)),...patch};
      const payload=b64(JSON.stringify({alg,kid,typ:"oauth-wag+jwt"}))+"."+b64(JSON.stringify(claims));
      const sig=alg==="ES256"?sign("sha256",Buffer.from(payload),{key:platform.privateKey,dsaEncoding:"ieee-p1363"}):sign(null,Buffer.from(payload),platform.privateKey);
      const assertion=name==="replay"?prior:payload+"."+b64(sig);
      prior=assertion;
      // Each deployment's documented resource, except the two explicit cross-tests.
      const form=resource=>new URLSearchParams({grant_type:upstream.JWT_BEARER,assertion,resource});
      let accepted=1;
      try{
        const token=await server.token(form(name==="catalog-resource"?scope:site));
        assert.equal(token.token_type,"Bearer");
        assert(token.access_token.startsWith("skwa1.")&&token.expires_in===300);
      }catch(e){assert(["invalid_target","invalid_grant"].includes(e.code));accepted=0}
      const result=await mf.dispatchFetch(endpoint,{method:"POST",headers:{"content-type":"application/x-www-form-urlencoded",
        "cf-connecting-ip":"192.0.2.44"},body:form(name==="root-resource"?site:scope).toString()});
      assert([200,400].includes(result.status));
      assert.equal(result.headers.get("cache-control"),"no-store");
      const response=await result.json();
      if(result.ok){
        assert.equal(result.headers.get("pragma"),"no-cache");
        assert(response.token_type==="Bearer"&&response.access_token.startsWith("dkw1.")&&response.expires_in<=180);
      }
      const actual=String(accepted)+Number(result.ok);
      assert.equal(actual,expected,name);
      console.log("Exchange",alg,name,actual);
    }
    assert.equal((await db.prepare("SELECT COUNT(*) AS n FROM catalog_grants").first()).n,0);
  }finally{await mf.dispose()}
}
(async()=>{
  const upstream=await import(uri(wag.replace('"./crypto"',JSON.stringify(uri(helpers)))));
  for(const alg of ["ES256","EdDSA"])await run(upstream,alg);
  console.log("Verified 30 isolated OAuth exchanges against ShipKey 5f0f7d6.");
})().catch(e=>{console.error(e.name,e.code,e.stack?.match(/shipkey-oauth[.]cjs:(\d+)/)?.[1]);process.exitCode=1});
