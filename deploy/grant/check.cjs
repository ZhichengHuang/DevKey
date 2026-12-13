// A test-only loopback adapter connects the actual Rust transport to two
// unpacked Workers. It provisions synthetic keys and never calls the Internet.
const assert=require("node:assert/strict");
const {Miniflare,Response,convertV4MiniflareOptions}=require("miniflare");
const {resolve}=require("node:path");
const {readFileSync,readdirSync}=require("node:fs");
const {generateKeyPairSync,randomBytes,sign,createHash}=require("node:crypto");
const {createServer}=require("node:http");
const {spawn}=require("node:child_process");
const {once}=require("node:events");
const b64=bytes=>Buffer.from(bytes).toString("base64url");
const hash=(...parts)=>{const h=createHash("sha256");for(const p of parts)h.update(p);return b64(h.digest())};
const issuer=generateKeyPairSync("ed25519"),signer=generateKeyPairSync("ed25519");
const phone=generateKeyPairSync("ec",{namedCurve:"prime256v1"});
const point=phone.publicKey.export({format:"der",type:"spki"}).subarray(-65);
const pub=point.toString("base64");
const site="https://accounts.example.org";
const owner=hash("devkey.account.v1\0",site,"\0",point);
const target={gateway:"catalog.example.org",environment:"demo",provider:"openai",issuer:issuer.publicKey.export({format:"jwk"}).x};
const audience="https://"+target.gateway+"/openai/v1/models";
const resource=hash(["devkey.cloud.catalog.test.v1",site,audience,target.environment,target.issuer].join("\0"));
const signature=s=>sign("sha256",Buffer.from(s),phone.privateKey).toString("base64");
const limit=namespace_id=>({namespace_id,simple:{limit:60,period:60}});
const worker=(root,bindings,settings)=>new Miniflare(convertV4MiniflareOptions({
  modules:[{type:"ESModule",path:resolve(root,"build/index.js")},{type:"CompiledWasm",path:resolve(root,"build/index_bg.wasm")}],
  modulesRoot:resolve(root,"build"),host:"127.0.0.1",cf:false,compatibilityDate:"2026-03-01",bindings,...settings
}));
async function run(){
  const [accounts,edge]=process.argv.slice(2);
  assert(accounts&&edge,"pass the two verified Worker directories");
  const doc=b64(JSON.stringify({v:1,at:Date.now()-100,pools:{demo:{provider:"openai",origin:"test",
    members:[{id:"only",kind:"plan",secret:"DEVKEY_OPENAI_TEST_SLOT_1"}]}}}));
  const envelope=JSON.stringify({doc,sig:b64(sign(null,Buffer.from("shipkey-pools:v1."+doc),signer.privateKey))});
  const a=worker(accounts,{AUDIENCE:site,REGISTRATION:"open",GRANT_STATE:"catalog-test",GRANT_GATEWAY:target.gateway,
    GRANT_ENVIRONMENT:target.environment,GRANT_PROVIDER:target.provider,GRANT_PUBLIC_KEY:target.issuer,
    GRANT_SEED:issuer.privateKey.export({format:"jwk"}).d},
    {d1Databases:["DB"],ratelimits:{AUTH_LIMIT:limit("10101"),GRANT_LIMIT:limit("10102")},
      outboundService:()=>{throw Error("unexpected network call")}});
  let calls=0,code;
  const g=worker(edge,{CATALOG_STATE:"pool-catalog",GATEWAY_HOST:target.gateway,ENVIRONMENT:"demo",PROVIDER:"openai",
    POOL_ISSUER_ED25519:target.issuer,POOL_SIGNER_ED25519:signer.publicKey.export({format:"jwk"}).x,
    POOL_ALLOW_PAID:"false",POOL_ORIGIN:"test",DEVKEY_OPENAI_TEST_SLOT_1:"only_synthetic_secret",
    POOL_DOCUMENT_SHA256:createHash("sha256").update(envelope).digest("hex")},
    {kvNamespaces:["REVOCATIONS","POOL_STORE"],ratelimits:{INGRESS_LIMIT:limit("10103"),CATALOG_LIMIT:limit("10104")},
      outboundService:async req=>{
        assert.equal(req.url,"https://api.openai.com/v1/models");
        assert(req.headers.get("authorization")==="Bearer only_synthetic_secret");calls++;
        return new Response('{"data":[{"id":"sample-v1","extra":"ignored"}]}',{headers:{"content-type":"application/json"}});
      }});
  const raw=randomBytes(32),secret=b64(raw),timestamp=Math.floor(Date.now()/1000);
  const session_hash=hash("devkey.session.secret.v1\0",site,"\0",raw);
  const session_id=b64(Buffer.from(hash("devkey.session.label.v1\0",site,"\0",Buffer.from(session_hash,"base64url")),"base64url").subarray(0,16));
  const phonePost=async(path,value,login=false)=>{
    const headers={"content-type":"application/json","cf-connecting-ip":"192.0.2.17"};
    if(!login)headers.authorization="Bearer "+secret;
    const response=await a.dispatchFetch(site+"/v1/"+path,{method:"POST",headers,body:JSON.stringify(value)});
    assert.equal(response.status,200,path);return response.json();
  };
  let db;
  const sequence=[];
  const server=createServer(async(req,res)=>{
    try{
      const url="https://"+req.url.slice(1);
      const headers={"cf-connecting-ip":"192.0.2.18"};
      let reply;
      if(url===audience){
        assert.equal(req.method,"GET");assert(req.headers.authorization?.startsWith("Bearer sk1."));
        sequence.push("read");
        reply=await g.dispatchFetch(url,{headers:{...headers,authorization:req.headers.authorization}});
      }else{
        assert.equal(req.method,"POST");
        assert.equal(req.headers["content-type"],"application/json");assert(!req.headers.authorization);
        const path=url===site+"/v1/grants/request"?"request":"collect";
        assert.equal(url,site+"/v1/grants/"+path);sequence.push(path);
        const bytes=[];for await(const chunk of req)bytes.push(chunk);
        const body=Buffer.concat(bytes);
        assert.equal(Number(req.headers["content-length"]),body.length);
        if(path==="request"){
          const {claim,public_key}=JSON.parse(body);
          assert.equal(claim.owner,owner);
          await db.prepare("INSERT INTO devices(owner,device,public_key) VALUES(?,?,?)").bind(owner,claim.device,public_key).run();
        }
        reply=await a.dispatchFetch(url,{method:"POST",headers:{...headers,"content-type":"application/json"},body});
        if(path==="collect"&&sequence.length===2){
          const claim=await phonePost("grants/next",{});
          assert.deepEqual(claim.target,target);
          const message=["devkey.cloud.catalog.request.v1",site,owner,claim.device,claim.ticket,claim.issued,resource].join("\n");
          const short=hash("devkey.cloud.check.v1\0",message);
          code=short.slice(0,6)+"-"+short.slice(6,12);
          const proof=signature(["devkey.cloud.catalog.decision.v1","approve",session_id,message].join("\n"));
          const ack=await phonePost("grants/decide",{claim,approve:true,signature:proof,session_id});
          assert.equal(ack.state,"approved");
        }
      }
      assert.equal(reply.status,200);
      res.writeHead(200,{"content-type":reply.headers.get("content-type"),"cache-control":"no-store"});
      res.end(Buffer.from(await reply.arrayBuffer()));
    }catch(e){console.error("isolated bridge failed",e.code||e.name);res.writeHead(500);res.end()}
  });
  try{
    db=await a.getD1Database("DB");
    for(const name of readdirSync(resolve(accounts,"migrations")).sort()){
      const sql=readFileSync(resolve(accounts,"migrations",name),"utf8").replace(/^--.*$/gm,"");
      for(const statement of sql.trim().split(/\n(?=CREATE )/))await db.prepare(statement).run();
    }
    const login=signature(["devkey.session.v1",site,"enroll",pub,session_hash,timestamp].join("\n"));
    const user=await phonePost("session",{timestamp,session_hash,enroll:true,public_key:pub,signature:login},true);
    assert.equal(user.account_id,owner);
    await (await g.getKVNamespace("POOL_STORE")).put("pools",envelope);
    await (await g.getKVNamespace("REVOCATIONS")).put("revoked",JSON.stringify({at:Date.now()-50,revoked:[]}));
    server.listen(0,"127.0.0.1");await once(server,"listening");
    const child=spawn("cargo",["test","--manifest-path",resolve(__dirname,"Cargo.toml"),"--offline","--locked",
      "grant_client_with_packaged_workers","--","--ignored","--nocapture"],{
      env:{...process.env,DEVKEY_GRANT_TEST_ENDPOINT:"127.0.0.1:"+server.address().port,
        DEVKEY_GRANT_TEST_PROFILE:JSON.stringify({site,owner,target})},timeout:100000});
    let output="";
    for(const stream of [child.stdout,child.stderr])stream.on("data",chunk=>output+=chunk);
    const [exitCode]=await once(child,"close");
    assert.equal(exitCode,0,"Rust transport test failed after "+sequence.join(","));
    assert.deepEqual(sequence,["request","collect","collect","read"]);
    assert.equal(calls,1);
    assert(output.includes("Verified Rust client through both packaged Workers."));
    assert(output.includes("核对码 "+code));
    assert(!output.includes("sk1.")&&!output.includes("only_synthetic_secret")&&!output.includes(secret));
    console.log("Verified Rust client, matching phone code, pending poll, signed decision and exactly one isolated gateway read.");
  }finally{server.close();await Promise.all([a.dispose(),g.dispose()])}
}
run().catch(e=>{console.error(e);process.exitCode=1});
