// Drive actual workerd and isolated KV. The receiver never contacts OpenAI.
const assert = require("node:assert/strict");
const {generateKeyPairSync,sign} = require("node:crypto");
const {resolve} = require("node:path");
const {Miniflare,Response,convertV4MiniflareOptions} = require("miniflare");
const {privateKey,publicKey} = generateKeyPairSync("ed25519");
const host = "stream.example.com", site = "https://"+host;
const url = site+"/openai/v1/chat/completions", model = "example-text";
const gid = "cg-stream-test", key = "synthetic_key_for_stream";
const body = {model,stream:true,max_completion_tokens:32,messages:[{role:"user",content:"你好"}]};
const snapshot = (revoked=[],at=Date.now()-500)=>JSON.stringify({at,revoked});
const now = ()=>Math.floor(Date.now()/1000);
let original;
async function grant(changes={}) {
  const claims = {v:1,gid,iat:now()-1,exp:now()+90,env:"demo",p:["openai"],aud:url,...changes};
  if(original) return original.signGatewayToken(original.signing, {...claims,kid:original.signing.kid});
  const input="sk1."+Buffer.from(JSON.stringify(claims)).toString("base64url");
  return input+"."+sign(null,Buffer.from(input),privateKey).toString("base64url");
}
function delta(content,finish_reason=null){
  return "data: "+JSON.stringify({private:key,choices:[{index:0,delta:{content},finish_reason}]})+"\r\n\r\n";
}
const done="data: [DONE]\n\n";
const ok=delta("你好🙂")+delta("tail","stop")+done;
let checks=0;
async function run(variant){
  let mode="ok",calls=0,release;
  const bindings={GATEWAY_HOST:host,ENVIRONMENT:"demo",CATALOG_STATE:"chat-stream",CHAT_MODEL:model,
    STREAM_ISSUER_ED25519:publicKey.export({format:"jwk"}).x,STREAM_OPENAI_API_KEY:key};
  if(variant==="disabled") bindings.CATALOG_STATE="disabled";
  if(variant==="missing") {delete bindings.STREAM_OPENAI_API_KEY;bindings.OPENAI_API_KEY=key;}
  const mf=new Miniflare(convertV4MiniflareOptions({
    modules:[{type:"ESModule",path:resolve("build/index.js")},{type:"CompiledWasm",path:resolve("build/index_bg.wasm")}],
    modulesRoot:resolve("build"),compatibilityDate:"2026-03-01",cf:false,host:"127.0.0.1",kvNamespaces:["REVOCATIONS"],
    ratelimits:{INGRESS_LIMIT:{namespace_id:"10767",simple:{limit:60,period:60}},
      CHAT_LIMIT:{namespace_id:"10766",simple:{limit:variant==="limited"?1:30,period:60}}},
    bindings,outboundService:async req=>{
      calls++;
      assert.equal(req.method,"POST");
      assert.equal(req.url,"https://api.openai.com/v1/chat/completions");
      assert.equal(req.headers.get("authorization"),"Bearer "+key);
      assert.equal(req.headers.get("accept"),"text/event-stream");
      assert(!req.headers.has("x-private"));
      assert.deepEqual(await req.json(),body);
      const headers={"content-type":"text/event-stream; charset=utf-8","set-cookie":"bad=1","x-private":key};
      if(mode==="redirect")return new Response(key,{status:302,headers:{location:"https://other.example.com"}});
      if(mode==="401")return new Response(key,{status:401});
      if(mode==="wrong")return new Response(ok,{headers:{"content-type":"application/json"}});
      if(mode==="broken")return new Response(delta("partial","stop"),{headers});
      if(mode==="leak")return new Response(delta(key.slice(0,10))+delta(key.slice(10),"stop")+done,{headers});
      if(mode==="invalid")return new Response("data: {not json}\n\n",{headers});
      if(mode==="chunks") {
        return new Response(new ReadableStream({start(controller){
          const bytes=Buffer.from(delta("first🙂"));
          controller.enqueue(bytes.subarray(0,bytes.length-3));
          controller.enqueue(bytes.subarray(bytes.length-3));
          release=()=>{try{controller.enqueue(Buffer.from(delta("late","stop")+done));controller.close();}catch{}};
        }}),{headers});
      }
      return new Response(ok,{headers});
    }
  }));
  try{
    const kv=await mf.getKVNamespace("REVOCATIONS");
    const publish=value=>kv.put("revoked",value);
    await publish(snapshot());
    async function send({expected=200,forwarded=expected===200?1:0,token=grant(),dest=url,payload=body,headers={},method="POST"}={}){
      const before=calls;
      const r=await mf.dispatchFetch(dest,{method,headers:{"cf-connecting-ip":"192.0.2.1",authorization:"Bearer "+await token,
        "content-type":"application/json","x-private":"canary",...headers},body:method==="GET"?undefined:
        typeof payload==="string"?payload:JSON.stringify(payload)});
      assert.equal(r.status,expected,variant+" "+mode+" status");
      assert.equal(calls-before,forwarded);
      assert.equal(r.headers.get("cache-control"),"no-store");
      assert(!r.headers.has("x-private")&&!r.headers.has("set-cookie"));
      checks++;
      if(expected===200){
        assert.match(r.headers.get("content-type"),/^text\/event-stream/);
        return r;
      }
      assert(!(await r.text()).includes(key));
    }
    if(["disabled","missing"].includes(variant))return await send({expected:503});
    const answer=await (await send()).text();
    assert(answer.includes("你好🙂")&&answer.endsWith(done)&&!answer.includes(key));
    if(variant==="limited")return await send({expected:429});
    for(const dest of [url+"?x=1",site+"/openai/v1/models",site+"/v1/phone-models","https://other.example.com/openai/v1/chat/completions"])
      await send({dest,expected:404});
    await send({method:"GET",expected:404});
    for(const headers of [{"x-api-key":"second"},{origin:site},{"content-type":"text/plain"},{cookie:"session=test"}])
      await send({headers,expected:400});
    for(const edit of [{aud:site},{aud:site+"/openai/v1/models"},{exp:now()+200},{exp:now()-1},{env:"prod"},{p:["anthropic"]}])
      await send({token:grant(edit),expected:403});
    await send({token:(await grant())+".invalid",expected:403});
    await publish(snapshot([gid]));
    await send({expected:403});
    await kv.delete("revoked");
    await send({expected:503});
    await publish(snapshot());
    for(const payload of [{...body,model:"other"},{...body,tools:[]},{...body,stream:false},{...body,max_completion_tokens:65},
      {...body,messages:[{role:"system",content:"wrong"}]}," ".repeat(8193),JSON.stringify(body).replace("{",'{"model":"other",')])
      await send({payload,expected:400});
    for(mode of ["redirect","401","wrong"])await send({expected:502,forwarded:1});
    function interrupted(text){
      assert(text.includes("gateway_error")&&!text.includes("[DONE]")&&!text.includes("late")&&!text.includes(key)&&!text.includes('"stop"'),text);
    }
    for(mode of ["broken","leak","invalid"])interrupted(await (await send()).text());
    mode="chunks";
    for(const scenario of ["resume","revoke","missing","rollback","expired","idle"]){
      await publish(snapshot());
      const reply=await send({token:scenario==="expired"?grant({exp:now()+3}):grant()});
      const reader=reply.body.getReader();
      const first=await reader.read();
      assert(!first.done && Buffer.from(first.value).toString().includes("first🙂"));
      if(scenario==="revoke")await publish(snapshot([gid]));
      if(scenario==="missing")await kv.delete("revoked");
      if(scenario==="rollback")await publish(snapshot([],Date.now()-30000));
      if(scenario==="expired")await new Promise(done=>setTimeout(done,3200));
      if(scenario!=="idle")release();
      let tail="";
      for(;;){
        const chunk=await reader.read();
        if(chunk.done)break;
        tail+=Buffer.from(chunk.value).toString();
      }
      if(scenario==="idle")release();
      if(scenario==="resume")assert(tail.includes("late")&&tail.endsWith(done));
      else interrupted(tail);
    }
  }finally{await mf.dispose();}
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
  for(const v of ["normal","disabled","missing","limited"])await run(v);
  console.log("Verified "+checks+" isolated streaming requests with scoped sk1 and mid-stream revocation.");
})().catch(e=>{console.error(e);process.exitCode=1});
