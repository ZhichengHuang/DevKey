// No real keys or external hosts. The test-only Rust adapter sends a single
// loopback POST. The production binary has no loopback or HTTP switch.
const assert=require("node:assert/strict");
const {createServer}=require("node:http");
const {once}=require("node:events");
const {resolve}=require("node:path");
const {sign,generateKeyPairSync}=require("node:crypto");
const {spawn,execFileSync,spawnSync}=require("node:child_process");
const {Miniflare,Response,convertV4MiniflareOptions}=require("miniflare");
const root=process.argv[2];
assert(root,"expected a trusted, independently built edge directory");
const build=resolve(root,"build");
const host="stream.example.org",secret="synthetic_service_key";
const {publicKey,privateKey}=generateKeyPairSync("ed25519");
const issuer=publicKey.export({format:"jwk"}).x;
function compile(...args){
  const output=execFileSync("cargo",[...args,"--offline","--locked","--manifest-path",resolve(__dirname,"Cargo.toml"),
    "--message-format=json"],{encoding:"utf8",timeout:180000,maxBuffer:16*1024*1024});
  const bins=output.trim().split("\n").map(line=>JSON.parse(line).executable).filter(Boolean);
  assert.equal(bins.length,1);
  return bins[0];
}
const cli=compile("build","--bin","devkey-stream"),test=compile("test","--bin","devkey-stream","--no-run");
const endpoints={openai:"https://api.openai.com",xai:"https://api.x.ai",deepseek:"https://api.deepseek.com",openrouter:"https://openrouter.ai/api",ark:"https://ark.cn-beijing.volces.com"};
const event=(content,finish_reason=null)=>"data: "+JSON.stringify({choices:[{index:0,delta:{content},finish_reason}]})+"\n\n";
const limit=namespace_id=>({namespace_id,simple:{limit:60,period:60}});
let total=0,forwarded=0;
async function run(provider){
  const mode=provider==="openai"?"chat-stream":"chat-"+provider,model=provider==="openrouter"?"org/example-text":"example-text";
  const path=(provider==="ark"?"/api/v3/chat/completions":"/v1/chat/completions"),url="https://"+host+"/"+provider+path;
  const args=[host,"demo",mode,model,issuer];
  const report=JSON.parse(execFileSync(cli,["inspect",...args],{encoding:"utf8"}));
  assert.deepEqual(report,{method:"POST",provider,model,environment:"demo",audience:url,upstream:endpoints[provider]+path,issuer,maxTokens:64,mayBill:true});
  const invalid=spawnSync(cli,["send-approved",...args],{input:JSON.stringify({grant:"invalid",text:"canary",maxTokens:1}),encoding:"utf8"});
  assert.equal(invalid.status,1);assert(!invalid.stdout&&!invalid.stderr.includes("canary"));
  let scenario,posts,calls,grant,failed,kv;
  const publish=(revoked=[])=>kv.put("revoked",JSON.stringify({at:Date.now()-75,revoked}));
  const gid="cg-"+provider+"-fixture";
  const mf=new Miniflare(convertV4MiniflareOptions({
    modules:[{type:"ESModule",path:resolve(build,"index.js")},{type:"CompiledWasm",path:resolve(build,"index_bg.wasm")}],
    modulesRoot:build,compatibilityDate:"2026-03-01",cf:false,host:"127.0.0.1",kvNamespaces:["REVOCATIONS"],
    ratelimits:{INGRESS_LIMIT:limit("10613"),CHAT_LIMIT:limit("10614")},
    bindings:{GATEWAY_HOST:host,ENVIRONMENT:"demo",CATALOG_STATE:mode,CHAT_MODEL:model,
      STREAM_ISSUER_ED25519:issuer,["STREAM_"+provider.toUpperCase()+"_API_KEY"]:secret},
    outboundService:async req=>{
      calls++;
      try{
        assert.equal(req.method,"POST");assert.equal(req.url,endpoints[provider]+path);
        assert.equal(req.headers.get("authorization"),"Bearer "+secret);
        assert.deepEqual(await req.json(),{model,stream:true,[provider==="openai"?"max_completion_tokens":"max_tokens"]:32,
          messages:[{role:"user",content:"测试"}]});
        if(scenario==="during")await publish([gid]);
        const raw=event("测试")+event("🙂","stop")+(scenario==="partial"?"":"data: [DONE]\n\n");
        return new Response(raw,{headers:{"content-type":"text/event-stream"}});
      }catch{failed=true;return new Response(null,{status:500})}
    }
  }));
  const server=createServer(async(req,res)=>{
    try{
      posts++;assert.equal(req.method,"POST");assert.equal("https:/"+req.url,url);
      assert.equal(req.headers.authorization,"Bearer "+grant);
      const chunks=[];for await(const part of req)chunks.push(part);
      const body=Buffer.concat(chunks);
      assert.equal(+req.headers["content-length"],body.length);
      if(scenario==="redirect"){
        res.writeHead(307,{location:"/forbidden"});
        res.end();return;
      }
      const reply=await mf.dispatchFetch(url,{method:"POST",body,headers:{"cf-connecting-ip":"192.0.2.4",
        "content-type":req.headers["content-type"],authorization:req.headers.authorization}});
      const data=Buffer.from(await reply.arrayBuffer());
      assert.equal(reply.status,["during","revoked"].includes(scenario)?403:200);
      const headers={"content-type":reply.headers.get("content-type")||"text/plain"};
      if(scenario==="compressed")headers["content-encoding"]="gzip";
      if(scenario==="mime")headers["content-type"]="text/plain";
      res.writeHead(reply.status,headers);
      res.end(data);
    }catch{failed=true;res.writeHead(500);res.end()}
  });
  try{
    kv=await mf.getKVNamespace("REVOCATIONS");
    server.listen(0,"127.0.0.1");await once(server,"listening");
    for(scenario of ["ok","partial","revoked","during","wrong-scope","redirect","compressed","mime"]){
      posts=calls=0;failed=false;
      await publish(scenario==="revoked"?[gid]:[]);
      const now=Math.floor(Date.now()/1000);
      const claims={v:1,iat:now-1,exp:now+90,gid,p:[provider],aud:scenario==="wrong-scope"?"https://"+host:url,env:"demo"};
      const head="sk1."+Buffer.from(JSON.stringify(claims)).toString("base64url");
      grant=head+"."+sign(null,Buffer.from(head),privateKey).toString("base64url");
      const child=spawn(test,["tests::isolated_client","--exact","--ignored"],{timeout:45000,
        env:{...process.env,STREAM_TEST_PUBLIC:issuer,STREAM_TEST_MODE:mode,STREAM_TEST_FIXTURE:grant,
        STREAM_TEST_ADDR:"127.0.0.1:"+server.address().port,
        STREAM_TEST_EXPECT:scenario==="ok"?"ok":scenario==="wrong-scope"?"denied":"lost"}});
      let output="";for(const pipe of [child.stdout,child.stderr])pipe.on("data",b=>output+=b);
      const [code]=await once(child,"close");
      assert.equal(code,0,provider+" "+scenario+" client failed");
      assert(output.includes("1 passed")&&!output.includes(grant)&&!output.includes(secret));
      assert(!failed,provider+" "+scenario+" bridge failed");
      assert.equal(posts,Number(scenario!=="wrong-scope"));
      assert.equal(calls,Number(!["wrong-scope","revoked","redirect"].includes(scenario)));
      total++;forwarded+=calls;
    }
  }finally{server.close();await mf.dispose()}
}
(async()=>{
  for(const p of Object.keys(endpoints))await run(p);
  assert.equal(total,40);assert.equal(forwarded,25);
  console.log("Verified 40 Rust stream client cases with five isolated gateway targets and 25 simulated forwards.");
})().catch(e=>{console.error(e);process.exitCode=1});
