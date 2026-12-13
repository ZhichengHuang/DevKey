// Two WebSocket pairs, the packaged gateway and a local substitute for OpenAI.
const assert = require("node:assert/strict");
const {generateKeyPairSync,sign} = require("node:crypto");
const {resolve} = require("node:path");
const {Miniflare,Response,WebSocketPair,convertV4MiniflareOptions} = require("miniflare");
const {privateKey,publicKey}=generateKeyPairSync("ed25519");
const model="example-realtime",host="realtime.example.com",site="https://"+host;
const url=site+"/openai/v1/realtime?model="+model;
const secret="synthetic_realtime_key", gid="cg-realtime-001",id="resp-fake";
const create={type:"response.create",response:{output_modalities:["text"],max_output_tokens:32,
  input:[{type:"message",role:"user",content:[{type:"input_text",text:"测试"}]}]}};
const hello={type:"session.created",session:{model,client_secret:secret}};
const started={type:"response.created",response:{id,status:"in_progress"}};
const delta=text=>({type:"response.output_text.delta",response_id:id,delta:text});
const finished=text=>({type:"response.output_text.done",response_id:id,text});
const done={type:"response.done",response:{id,status:"completed",hidden:secret}};
const now=()=>Math.floor(Date.now()/1000);
let original;
async function grant(overrides={}){
  const claims={v:1,gid,env:"demo",iat:now()-1,exp:now()+90,p:["openai"],aud:url,...overrides};
  if(original)return original.signGatewayToken(original.signing,{...claims,kid:original.signing.kid});
  const input="sk1."+Buffer.from(JSON.stringify(claims)).toString("base64url");
  return input+"."+sign(null,Buffer.from(input),privateKey).toString("base64url");
}
function endpoint(ws){
  const events=[],waiters=[];
  function post(event) {
    if(waiters.length)waiters.shift()(event);
    else events.push(event);
  }
  ws.addEventListener("message",e=>post({message:e.data}));
  ws.addEventListener("close",e=>post({code:e.code,reason:e.reason}));
  ws.addEventListener("error",()=>post({error:true}));
  ws.accept();
  return {ws,send:v=>ws.send(JSON.stringify(v)),next:()=>new Promise((resolve,reject)=>{
    if(events.length)return resolve(events.shift());
    const limit=setTimeout(()=>reject(new Error("missing WebSocket event")),7000);
    waiters.push(value=>{clearTimeout(limit);resolve(value)});
  })};
}
let attempts=0;
async function run(variant) {
  const bindings={GATEWAY_HOST:host,ENVIRONMENT:"demo",CATALOG_STATE:"realtime-text",REALTIME_MODEL:model,
    REALTIME_ISSUER_ED25519:publicKey.export({format:"jwk"}).x,REALTIME_OPENAI_API_KEY:secret};
  if(variant==="disabled") bindings.CATALOG_STATE="disabled";
  if(variant==="missing"){delete bindings.REALTIME_OPENAI_API_KEY;bindings.STREAM_OPENAI_API_KEY=secret;}
  let upstream, calls=0,mode="ok";
  const mf=new Miniflare(convertV4MiniflareOptions({
    modules:[{type:"ESModule",path:resolve("build/index.js")},{type:"CompiledWasm",path:resolve("build/index_bg.wasm")}],
    modulesRoot:resolve("build"),compatibilityDate:"2026-03-01",cf:false,host:"127.0.0.1",
    kvNamespaces:["REVOCATIONS"],bindings,
    ratelimits:{INGRESS_LIMIT:{namespace_id:"10769",simple:{limit:60,period:60}},
      REALTIME_LIMIT:{namespace_id:"10768",simple:{limit:variant==="limited"?1:30,period:60}}},
    outboundService:async req=>{
      calls++;
      assert.equal(req.url,"https://api.openai.com/v1/realtime?model="+model);
      assert.equal(req.method,"GET");
      assert.equal(req.headers.get("authorization"),"Bearer "+secret);
      assert.equal(req.headers.get("upgrade").toLowerCase(),"websocket");
      assert(!req.headers.has("x-canary"));
      if(mode==="redirect")return new Response(secret,{status:302,headers:{location:"https://other.invalid/"}});
      if(mode==="deny")return new Response(secret,{status:401});
      const pair=new WebSocketPair();
      upstream=endpoint(pair[1]);
      return new Response(null,{status:101,webSocket:pair[0],headers:{"x-private":secret}});
    }
  }));
  try {
    const kv=await mf.getKVNamespace("REVOCATIONS");
    const publish=(revoked=[],at=Date.now()-500)=>kv.put("revoked",JSON.stringify({at,revoked}));
    await publish();
    async function open({expected=101,changes={},dest=url,headers={},forwarded=expected===101?1:0}={}){
      const before=calls;
      const reply=await mf.dispatchFetch(dest,{headers:{"cf-connecting-ip":"192.0.2.1",upgrade:"websocket",
        "x-canary":"private",authorization:"Bearer "+await grant(changes),...headers}});
      attempts++;
      assert.equal(reply.status,expected,JSON.stringify({actual:reply.status,mode,variant,expected}));
      assert.equal(calls-before,forwarded);
      assert(!reply.headers.has("x-private"));
      if(expected!==101){
        assert(!reply.webSocket);
        assert(!(await reply.text()).includes(secret));
        return;
      }
      const client=endpoint(reply.webSocket);
      upstream.send(hello);
      const greeting=await client.next();
      assert.deepEqual(JSON.parse(greeting.message),{type:"session.created",session:{model}});
      return client;
    }
    async function submitted(options){
      const client=await open(options);
      client.send(create);
      assert.deepEqual(JSON.parse((await upstream.next()).message),{type:"response.create",
        response:{...create.response,conversation:"none",tool_choice:"none",tools:[]}});
      upstream.send(started);
      assert.deepEqual(JSON.parse((await client.next()).message),{type:"response.created"});
      return client;
    }
    async function closed(client,code){
      for(const peer of [client,upstream]){
        const end=await peer.next();
        assert.equal(end.code,code,JSON.stringify(end));
        assert(!end.reason.includes(secret));
      }
    }
    if(variant==="missing"||variant==="disabled")return await open({expected:503});
    if(variant==="limited")await require("./check-window.cjs").sameMinute();
    const client=await submitted();
    upstream.send(delta("你好🙂"));
    assert.deepEqual(JSON.parse((await client.next()).message),{type:"response.output_text.delta",delta:"你好🙂"});
    upstream.send(finished("你好🙂"));
    upstream.send(done);
    assert.deepEqual(JSON.parse((await client.next()).message),{type:"response.done",response:{status:"completed"}});
    await closed(client,1000);
    if(variant==="limited")return await open({expected:429});
    // The other authorities do not imply a realtime grant.
    for(const changes of [{aud:site},{aud:site+"/openai/v1/chat/completions"},{aud:site+"/openai/v1/realtime?model=other"},
          {p:["anthropic"]},{env:"prod"},{gid:"other-0001"},{exp:now()-1},{exp:now()+160}])
      await open({expected:403,changes});
    for(const dest of [url+"&debug=yes",url.replace(model,"another"),url.replace(host,"other.example.com"),site+"/v1/phone-models"])
      await open({dest,expected:404});
    for(const headers of [{cookie:"session=1"},{origin:site},{"x-api-key":"bad"},{"sec-websocket-protocol":"auth"}])
      await open({headers,expected:400});
    await open({headers:{authorization:"Bearer invalid"},expected:403});
    await publish([gid]);
    await open({expected:403});
    await kv.delete("revoked");
    await open({expected:503});
    await publish();
    for(mode of ["deny","redirect"])await open({expected:502,forwarded:1});
    mode="ok";
    for(const payload of [{type:"session.update"},{type:"input_audio_buffer.append"},
          {...create,response:{...create.response,tools:[{}]}},{...create,response:{...create.response,max_output_tokens:65}},
          {...create,response:{...create.response,output_modalities:["audio"]}}]){
      const bad=await open();
      bad.send(payload);
      await closed(bad,4008);
    }
    for(const raw of [new Uint8Array([1,2,3]),"a".repeat(16385),"{invalid"]){
      const bad=await open();
      bad.ws.send(raw);
      await closed(bad,4008);
    }
    const replay=await submitted();
    replay.send(create);
    await closed(replay,4008);
    for(const bad of [{type:"error",message:secret},{...delta("wrong"),response_id:"different"},
          {type:"response.function_call_arguments.delta",delta:"hidden"},done]){
      const badReply=await submitted();
      upstream.send(bad);
      await closed(badReply,4011);
    }
    const reflected=await submitted();
    upstream.send(delta(secret.slice(0,9)));
    upstream.send(delta(secret.slice(9)));
    await closed(reflected,4011);
    const revoked=await submitted();
    upstream.send(delta("first"));
    assert.equal(JSON.parse((await revoked.next()).message).delta,"first");
    await publish([gid]);
    upstream.send(delta("late"));
    await closed(revoked,4003);
    await publish();
    const before=await open();
    await publish([gid]);
    before.send(create);
    await closed(before,4003);
    for (const state of ["missing","rollback","revoked","expiry"]){
      await publish();
      const idle=await open({changes:state==="expiry"?{exp:now()+3}:{}});
      if(state==="missing")await kv.delete("revoked");
      if(state==="rollback")await publish([],Date.now()-30000);
      if(state==="revoked")await publish([gid]);
      await closed(idle,4003);
    }
    await publish();
    const left=await submitted();
    left.ws.close(1000,secret);
    const stopped=await upstream.next();
    assert.equal(stopped.code,4011);
    assert(!stopped.reason.includes(secret));
    const right=await submitted();
    upstream.ws.close(1000,secret);
    const end=await right.next();
    assert.equal(end.code,4011);
    assert(!end.reason.includes(secret));

  } finally {await mf.dispose()}
}
(async()=>{
  if(process.argv[2]){
    const bytes=require("node:fs").readFileSync(resolve(process.argv[2],"packages/issuer/src/crypto.ts"));
    assert.equal(require("node:crypto").createHash("sha256").update(bytes).digest("hex"),
      "65ae1adb1dcbac694259566581fce35da7413d9647dd5cf83333dbc60a930bfb");
    const source=require("node:module").stripTypeScriptTypes(bytes.toString());
    const signer=await import("data:text/javascript;base64,"+Buffer.from(source).toString("base64"));
    const signing=await signer.importSigningKey(privateKey.export({type:"pkcs8",format:"der"}).toString("base64"));
    assert.equal(signing.x,publicKey.export({format:"jwk"}).x);
    original={...signer,signing};
    console.log("Using ShipKey 5f0f7d6 signGatewayToken.");
  }
  for(const variant of ["normal","missing","disabled","limited"])await run(variant);
  console.log("Verified "+attempts+" isolated realtime WebSocket handshakes.");
})().catch(error=>{console.error(error);process.exitCode=1});
