// Node 24. Load pinned TypeScript in memory. Neither workerd instance can
// send an outbound provider request past its local synthetic receiver.
const assert = require("node:assert/strict");
const { createHash, generateKeyPairSync } = require("node:crypto");
const { readFileSync } = require("node:fs");
const { stripTypeScriptTypes } = require("node:module");
const { resolve } = require("node:path");
const { Miniflare, convertV4MiniflareOptions, Response, WebSocketPair } = require("miniflare");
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
const endpoints={
  openai:"https://api.openai.com/v1/models",anthropic:"https://api.anthropic.com/v1/models",
  xai:"https://api.x.ai/v1/models",deepseek:"https://api.deepseek.com/v1/models",
  fish:"https://api.fish.audio/model",ark:"https://ark.cn-beijing.volces.com/api/v3/models",elevenlabs:"https://api.elevenlabs.io/v1/models",openrouter:"https://openrouter.ai/api/v1/models",gemini:"https://generativelanguage.googleapis.com/v1beta/models"
};
const path=p=>p==="fish"?"/model":p==="gemini"?"/v1beta/models":p==="ark"?"/api/v3/models":"/v1/models";
const model=p=>({gemini:"models/synthetic-model",openrouter:"org/synthetic-model:free"})[p]??"synthetic-model";
const page=(p,raw)=>raw&&p==="fish"?{total:3,items:[
  {_id:model(p),visibility:"public",author:{_id:"omitted"},samples:[{audio:"omitted"}]},
  {_id:"private-model",visibility:"private"},{_id:"unlisted-model",visibility:"unlist"}
]}:raw&&p==="elevenlabs"?[{model_id:model(p),description:"not returned"}]:
  raw&&p==="gemini"?{models:[{name:model(p)}]}:{data:[{id:model(p)}]};
const results={allowed:0,denied:0,stricter:0};

function instance(provider, issuer, original, calls) {
  const secrets=Object.fromEntries(Object.keys(endpoints).map(p=>[p==="fish"?"FISH_AUDIO_KEY":p.toUpperCase()+"_API_KEY","synthetic_key_"+p]));
  const rules=[{key:issuer,gidPrefix:"cg-",maxSeconds:300,providers:[provider],audience:aud}];
  return new Miniflare(convertV4MiniflareOptions({
    host:"127.0.0.1", cf:false, compatibilityDate:"2026-03-01",
    modulesRoot:original ? gateway : build,
    modules:original ? modules : [
      {type:"ESModule",path:resolve(build,"index.js")},
      {type:"CompiledWasm",path:resolve(build,"index_bg.wasm")}
    ],
    bindings:original ? {...secrets, GRANT_PUBLIC_KEYS:JSON.stringify(rules),
      PROVIDERS:JSON.stringify({[provider]:{allow:[{methods:["GET"],path:path(provider)}]}}),
      REVOCATION_STORE_MAX_AGE_SECONDS:"120"} : {...secrets,
      CATALOG_STATE:"enabled", GATEWAY_HOST:host, ENVIRONMENT:"demo", PROVIDER:provider, ISSUER_ED25519:issuer},
    kvNamespaces:["REVOCATIONS"],
    ratelimits:{CATALOG_LIMIT:{namespace_id:"10762",simple:{limit:30,period:60}},
      INGRESS_LIMIT:{namespace_id:"10763",simple:{limit:60,period:60}}},
    outboundService:async req=>{
      calls.push([req.method, req.url, req.headers.get("authorization"), req.headers.get("x-api-key"),
        req.headers.get("anthropic-version"),req.headers.get("x-goog-api-key"),req.headers.get("xi-api-key")]);
      return new Response(JSON.stringify(page(provider,true)),{headers:{"content-type":"application/json"}});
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
    const url=aud+"/"+provider+path(provider);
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
        if(allow) assert.deepEqual(await reply.json(),page(provider,i===0));
        else {
          assert([400,401,403,404].includes(reply.status));
          await reply.text();
        }
      }
      if(kind==="allowed") {
        assert.deepEqual(from[0],from[1]);
        assert.deepEqual(from[1][0],["GET",endpoints[provider],
          ["anthropic","gemini","elevenlabs"].includes(provider)?null:"Bearer synthetic_key_"+provider,
          provider==="anthropic" ? "synthetic_key_anthropic" : null,
          provider==="anthropic" ? "2023-06-01" : null,
          provider==="gemini" ? "synthetic_key_gemini" : null,
          provider==="elevenlabs" ? "synthetic_key_elevenlabs" : null]);
      }
      from.forEach(list=>list.length=0);
      results[kind]++;
    }
    if(provider==="fish"){
      const grant=await api.signGatewayToken(key,{v:1,gid:"cg-11111111111111111111",env:"demo",
        iat:now-1,exp:now+180,p:[provider],aud,kid:key.kid});
      for(const [method,route,extra] of [
        ["GET","/model?self_only=true",{}],["GET","/model/other",{}],
        ["POST","/model",{}],["DELETE","/model/other",{}],
        ["POST","/v1/tts",{}],["POST","/v1/asr",{}],
        ["GET","/model",{"xi-api-key":"ambiguous"}],["GET","/model",{"x-api-key":grant}],
      ]){
        const reply=await workers[1].dispatchFetch(aud+"/fish"+route,{method,
          headers:{"cf-connecting-ip":"192.0.2.1",authorization:"Bearer "+grant,...extra}});
        assert([400,403,404].includes(reply.status));
        await reply.text();
        assert.equal(from[1].length,0);
      }
      console.log("Verified 8 Fish Audio refusals without outbound calls.");
    }
    if(provider==="ark"){
      const grant=await api.signGatewayToken(key,{v:1,gid:"cg-11111111111111111111",env:"demo",
        iat:now-1,exp:now+180,p:[provider],aud,kid:key.kid});
      // An Ark listing grant must not turn into a general Ark proxy.
      for(const [method,route,extra] of [
        ["GET","/ark/v1/models",{}],["GET","/ark/api/v3/models/other",{}],
        ["POST","/ark/api/v3/chat/completions",{}],["POST","/ark/api/v3/embeddings",{}],
        ["GET","/ark/api/v3/models",{"xi-api-key":"ambiguous"}],
        ["GET","/ark/api/v3/models",{"x-api-key":grant}],
      ]){
        const reply=await workers[1].dispatchFetch(aud+route,{method,
          headers:{"cf-connecting-ip":"192.0.2.1",authorization:"Bearer "+grant,...extra}});
        assert([400,403,404].includes(reply.status));
        await reply.text();
        assert.equal(from[1].length,0);
      }
      console.log("Verified 6 Ark route and credential refusals without outbound calls.");
    }
    if(provider==="elevenlabs"){
      await check("allowed",{},"GET","","xi-api-key");
      // A valid SDK grant does not permit a second credential, a different
      // resource or an operation with side effects. These are DevKey-only.
      const grant=await api.signGatewayToken(key,{v:1,gid:"cg-11111111111111111111",env:"demo",
        iat:now-1,exp:now+180,p:[provider],aud,kid:key.kid});
      for(const [method,address,headers] of [
        ["GET",url,{authorization:"Bearer "+grant}],
        ["GET",url,{"x-api-key":grant}],
        ["GET",url,{"xi-api-key":"synthetic_service_key"}],
        ["GET",aud+"/elevenlabs/v1/voices",{}],
        ["POST",aud+"/elevenlabs/v1/text-to-speech/synthetic",{}],
        ["GET",aud+"/elevenlabs/v1/convai/conversation",{upgrade:"websocket"}]
      ]){
        const reply=await workers[1].dispatchFetch(address,{method,
          headers:{"cf-connecting-ip":"192.0.2.1","xi-api-key":grant,...headers}});
        assert([400,403,404].includes(reply.status));
        await reply.text();
        assert.equal(from[1].length,0);
      }
      console.log("Verified 6 additional ElevenLabs refusals with no provider calls.");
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
async function compareStream(api,key,provider="openai"){
  const origin={openai:"https://api.openai.com",xai:"https://api.x.ai",deepseek:"https://api.deepseek.com",openrouter:"https://openrouter.ai/api",ark:"https://ark.cn-beijing.volces.com"}[provider];
  const openai=provider==="openai", limit=openai?"max_completion_tokens":"max_tokens";
  const binding=provider.toUpperCase()+"_API_KEY";
  const streamPath=(provider==="ark"?"/api/v3/chat/completions":"/v1/chat/completions");
  const site="https://stream.example.com", url=site+"/"+provider+streamPath;
  const model=provider==="openrouter"?"org/example-text":"example-text", secret="synthetic_stream_secret", id="cg-11111111111111111111";
  const input={model,stream:true,[limit]:32,messages:[{role:"user",content:"测试"}]};
  const rules=[{key:key.x,gidPrefix:"cg-",maxSeconds:120,providers:[provider],audience:url}];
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
        bindings:original?{[binding]:secret,GRANT_PUBLIC_KEYS:JSON.stringify(rules),
          PROVIDERS:JSON.stringify({[provider]:{allow:[{methods:["POST"],path:streamPath}]}}),
          REVOCATION_STORE_MAX_AGE_SECONDS:"120"}:{GATEWAY_HOST:"stream.example.com",ENVIRONMENT:"demo",
          CATALOG_STATE:openai?"chat-stream":"chat-"+provider,CHAT_MODEL:model,STREAM_ISSUER_ED25519:key.x,["STREAM_"+binding]:secret},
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
        p:[provider],aud:url,kid:key.kid,...claims});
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
        assert.deepEqual(calls[1][0],["POST",origin+streamPath,"Bearer "+secret,{...input,...params}]);
      }
      calls.forEach(c=>c.length=0);
      counts[kind]++;
    }
    await compareOne("matching");
    await compareOne("matching",{aud:[site,url]},{[limit]:64});
    for(const change of [{aud:site},{gid:revoked},{gid:"other-00000000000000"},{p:["anthropic"]},{exp:Math.floor(Date.now()/1000)-2}])
      await compareOne("shared",change);
    for(const change of [{model:"different"},{[limit]:65},{tools:[]},{stream:false},
                         {messages:[{role:"system",content:"different"}]}])await compareOne("stricter",{},change);
    await compareOne("stricter",{env:"other"});
    await compareOne("stricter",{},{},"?debug=yes");
    await compareOne("interrupted");
    assert.deepEqual(counts,{matching:2,shared:5,stricter:7,interrupted:1});
    if(openai)console.log("Verified 15 ShipKey stream comparisons: 2 matching forwards, 5 shared denials, 7 stricter requests and 1 mid-stream revocation difference.");
  }finally{
    await Promise.all(workers.map(w=>w.dispose()));
  }
}

function listen(ws) {
  const queue=[], pending=[];
  function record(value) {
    if (pending.length) pending.shift()(value);
    else queue.push(value);
  }
  ws.addEventListener("message", event=>record({data:event.data}));
  ws.addEventListener("close", event=>record({closed:event.code}));
  ws.addEventListener("error", ()=>record({error:true}));
  ws.accept();
  return {
    send:body=>ws.send(JSON.stringify(body)),
    close:()=>ws.close(1000,"finished"),
    read:(ms=7000)=>new Promise((resolve,reject)=>{
      if(queue.length)return resolve(queue.shift());
      const timeout=setTimeout(()=>reject(new Error("missing peer event")),ms);
      pending.push(event=>{clearTimeout(timeout);resolve(event)});
    })
  };
}
async function compareRealtime(api,key,defaultCache){
  const host="realtime.example.com", site="https://"+host, model="example-realtime";
  const url=site+"/openai/v1/realtime?model="+model;
  const gid="cg-11111111111111111111", secret="synthetic_realtime_key";
  const rules=[{key:key.x,gidPrefix:"cg-",maxSeconds:120,providers:["openai"],audience:url}];
  const workers=[],peers=[],calls=[[],[]];
  const publish=(kv,list)=>kv.put("revoked",JSON.stringify({at:Date.now()-500,revoked:list}));
  const counts={text:0,denied:0,stricter:0,restricted:0,revoked:0};
  try{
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
          PROVIDERS:JSON.stringify({openai:{allow:[{methods:["GET"],path:"/v1/realtime"}]}}),
          WS_RECHECK_SECONDS:"1",REVOCATION_STORE_MAX_AGE_SECONDS:"120",
          ...(defaultCache?{}:{REVOCATION_MAX_STALE_SECONDS:"2"})}:{
          GATEWAY_HOST:host,ENVIRONMENT:"demo",CATALOG_STATE:"realtime-text",
          REALTIME_MODEL:model,REALTIME_ISSUER_ED25519:key.x,REALTIME_OPENAI_API_KEY:secret},
        kvNamespaces:["REVOCATIONS"],
        ratelimits:{REALTIME_LIMIT:{namespace_id:"10768",simple:{limit:30,period:60}},
          INGRESS_LIMIT:{namespace_id:"10769",simple:{limit:60,period:60}}},
        outboundService:async req=>{
          calls[i].push([req.method,req.url,req.headers.get("authorization"),req.headers.get("upgrade")]);
          const pair=new WebSocketPair();
          peers[i]=listen(pair[1]);
          return new Response(null,{status:101,webSocket:pair[0]});
        }
      })));
    }
    const stores=await Promise.all(workers.map(w=>w.getKVNamespace("REVOCATIONS")));
    for(const store of stores)await publish(store,[revoked]);
    async function check(kind,change={},suffix=""){
      const now=Math.floor(Date.now()/1000);
      const token=await api.signGatewayToken(key,{v:1,gid,env:"demo",iat:now-1,exp:now+90,
        p:["openai"],aud:url,kid:key.kid,...change});
      for(const [i,worker] of workers.entries()){
        const reply=await worker.dispatchFetch(url+suffix,{headers:{"cf-connecting-ip":"192.0.2.1",
          authorization:"Bearer "+token,upgrade:"websocket"}});
        const allow=kind!=="denied" && !(i===1 && kind==="stricter");
        assert.equal(reply.status===101,allow,JSON.stringify({i,kind,change,suffix,status:reply.status}));
        assert.equal(calls[i].length,Number(allow));
        if(!allow){
          assert([400,401,403,404].includes(reply.status));
          await reply.text();
          continue;
        }
        const peer=peers[i],client=listen(reply.webSocket);
        if(kind==="stricter"){client.close();continue}
        assert.deepEqual(calls[i][0],["GET","https://api.openai.com/v1/realtime?model="+model,"Bearer "+secret,"websocket"]);
        peer.send({type:"session.created",session:{model}});
        assert.equal(JSON.parse((await client.read()).data).session.model,model);
        if(kind==="revoked"){
          const started=performance.now();
          await publish(stores[i],[gid,revoked]);
          const limit=i===0 && defaultCache ? 75000 : 7000;
          const ends=await Promise.all([client.read(limit),peer.read(limit)]);
          for(const event of ends)assert.equal(event.closed,i===0?1008:4003);
          console.log(i===0?"ShipKey":"DevKey","idle close in local workerd (ms)",Math.round(performance.now()-started));
          continue;
        }
        if(kind==="restricted"){
          const event={type:"session.update",session:{instructions:"test only"}};
          client.send(event);
          if(i===0){
            assert.deepEqual(JSON.parse((await peer.read()).data),event);
            client.close();
          }else{
            for(const side of [peer,client])assert.equal((await side.read()).closed,4008);
          }
          continue;
        }
        const input=[{type:"message",role:"user",content:[{type:"input_text",text:"测试"}]}];
        const request={type:"response.create",response:{output_modalities:["text"],max_output_tokens:32,input}};
        client.send(request);
        const sent=JSON.parse((await peer.read()).data);
        assert.deepEqual(sent,i===0?request:{...request,response:{...request.response,conversation:"none",tools:[],tool_choice:"none"}});
        peer.send({type:"response.created",response:{id:"r",status:"in_progress"}});
        assert.equal(JSON.parse((await client.read()).data).type,"response.created");
        peer.send({type:"response.output_text.delta",response_id:"r",delta:"测试🙂"});
        assert.equal(JSON.parse((await client.read()).data).delta,"测试🙂");
        peer.send({type:"response.output_text.done",response_id:"r",text:"测试🙂"});
        peer.send({type:"response.done",response:{id:"r",status:"completed"}});
        if(i===0)assert.equal(JSON.parse((await client.read()).data).type,"response.output_text.done");
        assert.equal(JSON.parse((await client.read()).data).response.status,"completed");
        if(i===0)client.close();
        else assert.equal((await client.read()).closed,1000);
        assert.equal((await peer.read()).closed,1000);
      }
      calls.forEach(list=>list.length=0);
      counts[kind]++;
    }
    await check("text");
    await check("text",{aud:[url,"https://unused.invalid"]});
    for(const change of [{aud:site},{gid:revoked},{gid:"other-00000000000000"},{p:["anthropic"]},{exp:Math.floor(Date.now()/1000)-2}])
      await check("denied",change);
    await check("stricter",{env:"other"});
    await check("stricter",{},"&debug=yes");
    await check("restricted");
    await check("revoked");
    assert.deepEqual(counts,{text:2,denied:5,stricter:2,restricted:1,revoked:1});
    console.log("Verified 11 ShipKey WebSocket comparisons: 2 text exchanges, 5 shared denials, 2 stricter handshakes, 1 restricted event and 1 idle revocation.");
  }finally{
    await Promise.all(workers.map(w=>w.dispose()));
  }
}

async function main() {
  const api=await import("data:text/javascript;base64,"+Buffer.from(signer).toString("base64"));
  const {privateKey}=generateKeyPairSync("ed25519");
  const key=await api.importSigningKey(privateKey.export({type:"pkcs8",format:"der"}).toString("base64"));
  if(process.argv[4]==="--realtime")return compareRealtime(api,key,false);
  if(process.argv[4]==="--realtime-default-cache")return compareRealtime(api,key,true);
  if(process.argv[4]==="--stream-providers"){
    for(const provider of ["xai","deepseek","openrouter","ark"])await compareStream(api,key,provider);
    console.log("Verified 60 additional ShipKey stream comparisons: 8 matching forwards, 20 shared denials, 28 stricter requests and 4 mid-stream revocation differences.");
    return;
  }
  if(process.argv[4]==="--stream")return compareStream(api,key);
  if(process.argv[4]==="--fish"){
    await compare(api,key,"fish");
    assert.deepEqual(results,{allowed:2,denied:8,stricter:6});
    console.log("Verified 16 Fish Audio comparisons: 2 matching forwards, 8 shared denials and 6 extra DevKey refusals.");
    return;
  }
  if(process.argv[4]==="--ark"){
    await compare(api,key,"ark");
    assert.deepEqual(results,{allowed:2,denied:8,stricter:6});
    console.log("Verified 16 Ark comparisons: 2 matching forwards, 8 shared denials and 6 extra DevKey refusals.");
    return;
  }
  if(process.argv[4]==="--elevenlabs"){
    await compare(api,key,"elevenlabs");
    assert.deepEqual(results,{allowed:3,denied:8,stricter:6});
    console.log("Verified 17 ElevenLabs comparisons: 3 matching forwards, 8 shared denials and 6 extra DevKey refusals.");
    return;
  }
  if(process.argv[4]==="--providers"){
    for(const p of ["xai","deepseek","openrouter","gemini"])await compare(api,key,p);
    assert.deepEqual(results,{allowed:8,denied:32,stricter:24});
    console.log("Verified 64 additional ShipKey provider comparisons: 8 matching forwards, 32 shared denials, 24 extra DevKey refusals.");
    return;
  }
  assert.equal(process.argv[4],undefined,"unknown mode");
  for(const provider of ["openai","anthropic"]) await compare(api,key,provider);
  assert.deepEqual(results,{allowed:5,denied:16,stricter:11});
  console.log("Verified 32 workerd comparisons against ShipKey 5f0f7d6: 5 matching forwards, 16 shared denials, 11 extra DevKey refusals.");
}
main().catch(e=>{ console.error(e);process.exitCode=1; });
