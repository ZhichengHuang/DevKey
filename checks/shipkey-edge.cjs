// Node 24. Load pinned TypeScript in memory. Neither workerd instance can
// send an outbound provider request past its local synthetic receiver.
const assert = require("node:assert/strict");
const { createHash, generateKeyPairSync } = require("node:crypto");
const { readFileSync } = require("node:fs");
const { stripTypeScriptTypes } = require("node:module");
const { resolve } = require("node:path");
const { Miniflare, convertV4MiniflareOptions, Response } = require("miniflare");
const [source, packageDir] = process.argv.slice(2);
assert(source && packageDir, "expected trusted ShipKey checkout and unpacked DevKey edge directory");
const build = resolve(packageDir, "build");
const gateway = resolve(source, "packages/gateway/src");
const hashes = {
  index: "0c4432c6fa19d67dcf1b3b798b87ebc6cada80aa62f80024765db188c77fa881",
  jwt: "b463bd38d6619f1d19c61cfdf0c6152d936f1f5cac27cfb8f2f48eee6be23ba3",
  pools: "b3b57625964795374f2e33815872cf32c2e3a201ea4a868771a5b102a3c3e851",
  providers: "52ed321b74a03d7fdf879d68d4c8525b581462b0713a0038a8a9687aeab24c0b",
  revocations: "cb9e1a88746fa2d54e0792724b0a799ab45741c97cad2d37790f7c5d6f4cfe10",
  token: "4f99f0aeaa53eda384ed981c150853d5575fe828abf5cd660fbb78eda61c4a77",
  websocket: "2f040e1b8d68f3656587bb0fb07af2307ac257164e980b96d23b91ba01cd54ba",
};
function checked(path, hash) {
  const bytes = readFileSync(path);
  assert.equal(createHash("sha256").update(bytes).digest("hex"), hash);
  return stripTypeScriptTypes(bytes.toString());
}
const modules = Object.entries(hashes).map(([name, hash])=>({
  type:"ESModule", path:resolve(gateway,name), contents:checked(resolve(gateway,name+".ts"),hash)
}));
const signer = checked(resolve(source, "packages/issuer/src/crypto.ts"),
  "65ae1adb1dcbac694259566581fce35da7413d9647dd5cf83333dbc60a930bfb");

const host="catalog.example.com", aud="https://"+host;
const revoked="cg-00000000000000001234";
const page={data:[{id:"synthetic-model"}]};
const results={allowed:0,denied:0,stricter:0};

function instance(provider, issuer, original, calls) {
  const secrets={OPENAI_API_KEY:"synthetic_key_openai",ANTHROPIC_API_KEY:"synthetic_key_anthropic"};
  const rules=[{key:issuer,gidPrefix:"cg-",maxSeconds:300,providers:[provider],audience:aud}];
  return new Miniflare(convertV4MiniflareOptions({
    host:"127.0.0.1", cf:false, compatibilityDate:"2026-03-01",
    modulesRoot:original ? gateway : build,
    modules:original ? modules : [
      {type:"ESModule",path:resolve(build,"index.js")},
      {type:"CompiledWasm",path:resolve(build,"index_bg.wasm")}
    ],
    bindings:original ? {...secrets, GRANT_PUBLIC_KEYS:JSON.stringify(rules),
      PROVIDERS:JSON.stringify({[provider]:{allow:[{methods:["GET"],path:"/v1/models"}]}}),
      REVOCATION_STORE_MAX_AGE_SECONDS:"120"} : {...secrets,
      CATALOG_STATE:"enabled", GATEWAY_HOST:host, ENVIRONMENT:"demo", PROVIDER:provider, ISSUER_ED25519:issuer},
    kvNamespaces:["REVOCATIONS"],
    ratelimits:{CATALOG_LIMIT:{namespace_id:"10762",simple:{limit:30,period:60}},
      INGRESS_LIMIT:{namespace_id:"10763",simple:{limit:60,period:60}}},
    outboundService:async req=>{
      calls.push([req.method, req.url, req.headers.get("authorization"), req.headers.get("x-api-key"),
        req.headers.get("anthropic-version")]);
      return new Response(JSON.stringify(page),{headers:{"content-type":"application/json"}});
    }
  }));
}

async function compare(api, key, provider) {
  const from=[[],[]], workers=[];
  try {
    workers.push(instance(provider,key.x,true,from[0]));
    workers.push(instance(provider,key.x,false,from[1]));
    const snapshot=JSON.stringify({at:Date.now()-1000,revoked:[revoked]});
    for(const worker of workers) {
      await (await worker.getKVNamespace("REVOCATIONS")).put("revoked",snapshot);
    }
    const url=aud+"/"+provider+"/v1/models";
    const now=Math.floor(Date.now()/1000);
    async function check(kind, change={}, method="GET", suffix="", header="authorization") {
      const grant=await api.signGatewayToken(key,{v:1,gid:"cg-11111111111111111111",env:"demo",
        iat:now-1,exp:now+180,p:[provider],aud,kid:key.kid,...change});
      const headers={"cf-connecting-ip":"192.0.2.1"};
      if(header) headers[header]=header==="authorization"?"Bearer "+grant:grant;
      if(provider==="anthropic") headers["anthropic-version"]="2023-06-01";
      for (const [i, worker] of workers.entries()) {
        const reply=await worker.dispatchFetch(url+suffix,{method,headers});
        const allow=kind==="allowed" || (kind==="stricter" && i===0);
        assert.equal(reply.status===200,allow,JSON.stringify({provider,i,kind,status:reply.status,change,suffix}));
        assert.equal(from[i].length,Number(allow));
        if(allow) assert.deepEqual(await reply.json(),page);
        else {
          assert([400,401,403,404].includes(reply.status));
          await reply.text();
        }
      }
      if(kind==="allowed") {
        assert.deepEqual(from[0],from[1]);
        assert.deepEqual(from[1][0],["GET","https://api."+provider+".com/v1/models",
          provider==="openai" ? "Bearer synthetic_key_openai" : null,
          provider==="anthropic" ? "synthetic_key_anthropic" : null,
          provider==="anthropic" ? "2023-06-01" : null]);
      }
      from.forEach(list=>list.length=0);
      results[kind]++;
    }
    await check("allowed");
    await check("allowed",{aud:["https://unused.invalid",aud]});
    await check(provider==="anthropic"?"allowed":"stricter",{},"GET","","x-api-key");
    for(const change of [{gid:revoked},{p:["other"]},{aud:"https://other.invalid"},
                         {exp:now-10},{gid:"other-00000000000000"},{exp:now+900}]) {
      await check("denied",change);
    }
    await check("denied",{},"POST");
    await check("denied",{},"GET","",null);
    for(const change of [{env:"other"},{iat:undefined},{exp:now+450}]) {
      await check("stricter",change);
    }
    await check("stricter",{},"GET","?page=2");
    await check("stricter",{},"GET","/extra");
  } finally {
    await Promise.all(workers.map(worker=>worker.dispose()));
  }
}
// Keep streaming totals separate from the original model-list baseline.
async function compareStream(api,key){
  const site="https://stream.example.com", url=site+"/openai/v1/chat/completions";
  const model="example-text", secret="synthetic_stream_secret", id="cg-11111111111111111111";
  const input={model,stream:true,max_completion_tokens:32,messages:[{role:"user",content:"测试"}]};
  const rules=[{key:key.x,gidPrefix:"cg-",maxSeconds:120,providers:["openai"],audience:url}];
  const workers=[],calls=[[],[]],release=[];
  const counts={matching:0,shared:0,stricter:0,interrupted:0};
  const delta=(content,finish_reason=null)=>"data: "+JSON.stringify({
    choices:[{index:0,delta:{content},finish_reason}]})+"\n\n";
  const first=delta("测试🙂"),last=delta("late","stop")+"data: [DONE]\n\n";
  const publish=(kv,list=[])=>kv.put("revoked",JSON.stringify({at:Date.now()-1000,revoked:list}));
  let pause=false;
  try {
    for(const i of [0,1]){
      const original=i===0;
      workers.push(new Miniflare(convertV4MiniflareOptions({
        host:"127.0.0.1",cf:false,compatibilityDate:"2026-03-01",
        modulesRoot:original?gateway:build,
        modules:original?modules:[
          {type:"ESModule",path:resolve(build,"index.js")},
          {type:"CompiledWasm",path:resolve(build,"index_bg.wasm")}
        ],
        bindings:original?{OPENAI_API_KEY:secret,GRANT_PUBLIC_KEYS:JSON.stringify(rules),
          PROVIDERS:JSON.stringify({openai:{allow:[{methods:["POST"],path:"/v1/chat/completions"}]}}),
          REVOCATION_STORE_MAX_AGE_SECONDS:"120"}:{GATEWAY_HOST:"stream.example.com",ENVIRONMENT:"demo",
          CATALOG_STATE:"chat-stream",CHAT_MODEL:model,STREAM_ISSUER_ED25519:key.x,STREAM_OPENAI_API_KEY:secret},
        kvNamespaces:["REVOCATIONS"],
        ratelimits:{CHAT_LIMIT:{namespace_id:"10766",simple:{limit:30,period:60}},
          INGRESS_LIMIT:{namespace_id:"10767",simple:{limit:60,period:60}}},
        outboundService:async req=>{
          calls[i].push([req.method,req.url,req.headers.get("authorization"),await req.json()]);
          const payload=pause ? new ReadableStream({start(c){
            c.enqueue(Buffer.from(first));
            release[i]=()=>{c.enqueue(Buffer.from(last));c.close()};
          }}) : first+last;
          return new Response(payload,{headers:{"content-type":"text/event-stream","set-cookie":"test=never"}});
        }
      })));
    }
    const stores=await Promise.all(workers.map(w=>w.getKVNamespace("REVOCATIONS")));
    for(const store of stores) await publish(store,[revoked]);
    async function compareOne(kind,claims={},params={},suffix=""){
      pause=kind==="interrupted";
      const now=Math.floor(Date.now()/1000);
      const token=await api.signGatewayToken(key,{v:1,gid:id,env:"demo",iat:now-1,exp:now+90,
        p:["openai"],aud:url,kid:key.kid,...claims});
      for(const [i,worker] of workers.entries()){
        const expected=kind==="matching" || pause || (kind==="stricter" && i===0);
        const result=await worker.dispatchFetch(url+suffix,{method:"POST",body:JSON.stringify({...input,...params}),
          headers:{"cf-connecting-ip":"192.0.2.1",authorization:"Bearer "+token,"content-type":"application/json"}});
        assert.equal(result.status===200,expected,JSON.stringify({i,kind,claims,params,status:result.status}));
        assert.equal(calls[i].length,Number(expected));
        if(!expected){
          assert([400,401,403,404].includes(result.status));
          await result.text();
          continue;
        }
        assert(!result.headers.has("set-cookie"));
        const reader=result.body.getReader();
        const part=await reader.read();
        let text=Buffer.from(part.value).toString();
        assert(text.includes("测试🙂"));
        if(pause){
          await publish(stores[i],[id,revoked]);
          release[i]();
        }
        for(;;){
          const {done,value}=await reader.read();
          if(done)break;
          text+=Buffer.from(value).toString();
        }
        if(pause && i===1){
          assert(text.includes("gateway_error")&&!text.includes("[DONE]")&&!text.includes("late"));
        }else{
          assert(text.includes("late")&&text.endsWith("data: [DONE]\n\n"));
        }
      }
      if(kind==="matching" || pause) {
        assert.deepEqual(calls[0],calls[1]);
        assert.deepEqual(calls[1][0],["POST","https://api.openai.com/v1/chat/completions","Bearer "+secret,{...input,...params}]);
      }
      calls.forEach(c=>c.length=0);
      counts[kind]++;
    }
    await compareOne("matching");
    await compareOne("matching",{aud:[site,url]},{max_completion_tokens:64});
    for(const change of [{aud:site},{gid:revoked},{gid:"other-00000000000000"},{p:["anthropic"]},{exp:Math.floor(Date.now()/1000)-2}])
      await compareOne("shared",change);
    for(const change of [{model:"different"},{max_completion_tokens:65},{tools:[]},{stream:false},
                         {messages:[{role:"system",content:"different"}]}])await compareOne("stricter",{},change);
    await compareOne("stricter",{env:"other"});
    await compareOne("stricter",{},{},"?debug=yes");
    await compareOne("interrupted");
    assert.deepEqual(counts,{matching:2,shared:5,stricter:7,interrupted:1});
    console.log("Verified 15 ShipKey stream comparisons: 2 matching forwards, 5 shared denials, 7 stricter requests and 1 mid-stream revocation difference.");
  }finally{
    await Promise.all(workers.map(w=>w.dispose()));
  }
}

async function main() {
  const api=await import("data:text/javascript;base64,"+Buffer.from(signer).toString("base64"));
  const {privateKey}=generateKeyPairSync("ed25519");
  const key=await api.importSigningKey(privateKey.export({type:"pkcs8",format:"der"}).toString("base64"));
  if(process.argv[4]==="--stream")return compareStream(api,key);
  for(const provider of ["openai","anthropic"]) await compare(api,key,provider);
  assert.deepEqual(results,{allowed:5,denied:16,stricter:11});
  console.log("Verified 32 workerd comparisons against ShipKey 5f0f7d6: 5 matching forwards, 16 shared denials, 11 extra DevKey refusals.");
}
main().catch(e=>{ console.error(e);process.exitCode=1; });
