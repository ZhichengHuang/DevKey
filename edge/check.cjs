// Deploy nothing. All workerd egress terminates at this synthetic receiver.
const assert = require("node:assert/strict");
const { generateKeyPairSync, sign } = require("node:crypto");
const { resolve } = require("node:path");
const { Miniflare, Response, convertV4MiniflareOptions } = require("miniflare");
const { privateKey, publicKey } = generateKeyPairSync("ed25519");
const issuer = publicKey.export({format: "jwk"}).x;
const host = "catalog.example.com";
const audience = "https://" + host;
const keys = {openai: "synthetic_openai_123456", anthropic: "synthetic_anthropic_123456"};
const gid = "cg-00000000000000001234";
const active = () => JSON.stringify({revoked: [], at: Date.now()-1000});
const sample = {data:[{id:"demo-model.v1"}]};

async function token(provider, overrides={}) {
  const now = Math.floor(Date.now()/1000);
  const claims = {v:1, gid, iat:now-2, exp:now+180, env:"demo", p:[provider], aud:audience, ...overrides};
  if (upstream) return upstream.signGatewayToken(upstream.key, {...claims,kid:upstream.key.kid});
  const input = "sk1." + Buffer.from(JSON.stringify(claims)).toString("base64url");
  return input + "." + sign(null, Buffer.from(input), privateKey).toString("base64url");
}

// Optional trusted source comparison. Execute only the checked, import-free bytes.
let upstream;
async function loadSource(root, file, digest) {
  const source = require("node:fs").readFileSync(resolve(root,"packages/issuer/src",file));
  assert.equal(require("node:crypto").createHash("sha256").update(source).digest("hex"),digest);
  const js = require("node:module").stripTypeScriptTypes(source.toString());
  return import("data:text/javascript;base64," + Buffer.from(js).toString("base64"));
}

async function publish(kv, revoked) {
  const at = Date.now()-500;
  if (upstream) {
    const writer = upstream.revokedPublisher(kv, undefined);
    assert(await upstream.publishRevoked(writer,async()=>revoked,at,"test"));
  } else {
    await kv.put("revoked", JSON.stringify({revoked, at}));
  }
}

const federated = process.argv[2] === "--federated";
let checked = 0;
async function test(provider, variant) {
  const requests = [];
  const other = provider === "openai" ? "anthropic" : "openai";
  const secret = keys[provider];
  let mode = "ok", kv;
  const bindings = {GATEWAY_HOST:host, CATALOG_STATE:"enabled", ENVIRONMENT:"demo", PROVIDER:provider,
    ISSUER_ED25519:issuer, OPENAI_API_KEY:keys.openai, ANTHROPIC_API_KEY:keys.anthropic};
  if (variant==="disabled") bindings.CATALOG_STATE="disabled";
  const receive = async req => {
    requests.push(req);
    const headers = {"content-type":"application/json; charset=utf-8","x-leak":secret,"set-cookie":"test=never"};
    switch (mode) {
      case "redirect": return new Response("",{status:302,headers:{location:"https://other.invalid/"}});
      case "error": return new Response(secret,{status:401});
      case "echo": return new Response(JSON.stringify({data:[{id:"echo-"+(federated?"sk-placeholder":secret)}]}),{headers});
      case "large": return new Response(" ".repeat(524288)+JSON.stringify(sample),{headers});
      case "malformed": return new Response('{"data":[],"data":[]}',{headers});
      case "wrong-type": return new Response(JSON.stringify(sample),{headers:{"content-type":"text/plain"}});
      case "expire": await new Promise(done=>setTimeout(done,2200)); break;
      case "revoke": await publish(kv,[gid]); break;
      case "rollback": await kv.put("revoked",JSON.stringify({revoked:[],at:Date.now()-60000})); break;
      case "outage": await kv.delete("revoked"); break;
    }
    return new Response(JSON.stringify({...sample,extra:secret}),{headers});
  };
  // Emulate only the documented fetch interface. No real OIDC or network access.
  const serviceBindings = {};
  let direct = 0;
  if (federated) {
    if (variant!=="disabled") bindings.CATALOG_STATE="federated-catalog";
    const slot = provider.toUpperCase()+"_FEDERATED";
    if (variant==="wrong") serviceBindings[other.toUpperCase()+"_FEDERATED"]=receive;
    else if (variant==="malformed") bindings[slot]="invalid";
    else if (variant!=="missing") serviceBindings[slot]=receive;
    if (variant==="unsupported") bindings.PROVIDER="gemini";
    if (variant==="normal") {
      delete bindings.OPENAI_API_KEY;
      delete bindings.ANTHROPIC_API_KEY;
    }
  } else if (variant==="missing") delete bindings[provider.toUpperCase()+"_API_KEY"];
  const mf = new Miniflare(convertV4MiniflareOptions({
    modules:[{type:"ESModule",path:resolve("build/index.js")},{type:"CompiledWasm",path:resolve("build/index_bg.wasm")}],
    modulesRoot:resolve("build"), compatibilityDate:"2026-03-01",
    cf:false,host:"127.0.0.1",kvNamespaces:["REVOCATIONS"],
    ratelimits:{INGRESS_LIMIT:{namespace_id:"10763",simple:{limit:variant==="ingress"?1:60,period:60}},
      CATALOG_LIMIT:{namespace_id:"10762",simple:{limit:variant==="limited"?1:30,period:60}}},
    bindings,
    serviceBindings,
    outboundService: federated ? async () => {
      direct++;
      return new Response("unexpected direct fetch",{status:500});
    } : receive
  }));
  try {
    kv = await mf.getKVNamespace("REVOCATIONS");
    const url = audience + "/" + provider + "/v1/models";
    const grant = await token(provider);
    const auth = {authorization:"Bearer " + grant, "x-private-header":"never"};
    async function attempt(status, calls=0, headers=auth, dest=url, method="GET") {
      const before=requests.length;
      const result=await mf.dispatchFetch(dest,{headers:{"cf-connecting-ip":"192.0.2.1",...headers},method});
      const text=await result.text();
      assert.equal(result.status,status,provider+" "+variant+" "+mode+" got "+result.status+" expected "+status);
      assert.equal(result.headers.get("cache-control"),"no-store");
      assert.equal(result.headers.get("x-content-type-options"),"nosniff");
      for(const name of ["x-leak","set-cookie","location","authorization","x-api-key"]) assert(!result.headers.has(name));
      assert.equal(direct,0);
      assert.equal(requests.length-before,calls);
      if (calls) {
        const req=requests[before], h=req.headers;
        assert.equal(req.url,"https://api."+provider+".com/v1/models");
        assert.equal(req.method,"GET");
        assert.equal(h.get("authorization"),!federated&&provider==="openai"?"Bearer "+secret:null);
        assert.equal(h.get("x-api-key"),!federated&&provider==="anthropic"?secret:null);
        assert.equal(h.get("anthropic-version"),provider==="anthropic"?"2023-06-01":null);
        assert(!h.has("x-private-header"));
        if (federated) assert(!JSON.stringify([...h]).includes(secret));
        assert(!JSON.stringify([...h]).includes(grant));
        assert(!JSON.stringify([...h]).includes(keys[other]));
      }
      assert(!text.includes(grant) && !text.includes(secret));
      if(status===200) assert.deepEqual(JSON.parse(text),sample);
      else assert.equal(text,({400:"invalid request",403:"denied",404:"not found",429:"too many requests",
                                      502:"provider unavailable",503:"unavailable"})[status]);
      checked++;
    }
    if(variant==="limited"||variant==="ingress")await require("./check-window.cjs").sameMinute();
    if (variant!=="normal") {
      await publish(kv,[]);
      if (variant==="legacy-present") {
        await attempt(200,1);
        mode="error";
        await attempt(502,1);
      } else if (variant==="ingress") {
        await attempt(403,0,{authorization:"Bearer sk1.invalid"});
        await attempt(429);
      } else if (variant==="limited") {
        await attempt(200,1);
        await attempt(429);
      } else await attempt(503);
      return;
    }
    await attempt(503);
    for(const bad of ["{}", "not json",JSON.stringify({at:Date.now()-125000,revoked:[]}),
                      JSON.stringify({at:Date.now()+60000,revoked:[]})]) {
      await kv.put("revoked",bad);
      await attempt(503);
    }
    await publish(kv,[gid]);
    await attempt(403);
    await kv.put("revoked",JSON.stringify({at:Date.now()-500,revoked:[],environments:["demo"]}));
    await attempt(403);
    await publish(kv,[]);
    await attempt(200,1);
    await attempt(403,0,{});
    await attempt(403,0,{authorization:"Bearer "+grant+"A"});
    await attempt(403,0,{...auth,"x-api-key":grant});
    await attempt(403,0,{authorization:"Bearer "+secret});
    await attempt(403,0,{authorization:"Bearer "+grant+", Bearer "+grant});
    if(provider==="anthropic") await attempt(200,1,{"x-api-key":grant});
    else await attempt(403,0,{"x-api-key":grant});
    for (const overrides of [{env:"other"},{p:[other]},{aud:"https://other.invalid"},
                            {exp:1},{iat:Math.floor(Date.now()/1000)-300},{gid:"wrong-1234"}]) {
      await attempt(403,0,{authorization:"Bearer "+await token(provider,overrides)});
    }
    for(const header of ["origin","cookie","api-key","x-http-method-override","x-goog-api-key"]) {
      await attempt(400,0,{...auth,[header]:"never"});
    }
    await attempt(404,0,auth,url,"POST");
    for(const dest of [url+"?q=1",url+"/extra",url.replace(provider,other),
                       url.replace("models","messages"),url.replace("https:","http:"),url.replace(host,"other.example.com")]) {
      await attempt(404,0,auth,dest);
    }
    for(mode of ["redirect","error","echo","large","malformed","wrong-type"]) await attempt(502,1);
    mode="expire";
    await attempt(403,1,{authorization:"Bearer "+await token(provider,{exp:Math.floor(Date.now()/1000)+2})});
    mode="rollback";
    await attempt(503,1);
    await publish(kv,[]);
    mode="revoke";
    await attempt(403,1);
    await attempt(403);
    await publish(kv,[]);
    mode="outage";
    await attempt(503,1);
    await attempt(503);
  } finally {
    await mf.dispose();
  }
}

async function main() {
  if(federated ? process.argv[3] : process.argv[2]) {
    const root=process.argv[federated ? 3 : 2];
    const crypto=await loadSource(root,"crypto.ts","65ae1adb1dcbac694259566581fce35da7413d9647dd5cf83333dbc60a930bfb");
    const store=await loadSource(root,"revoked-store.ts","ab004983be75c70f25b420270e9edd2305695dcfc44df2179072d1953acd35ac");
    const key=await crypto.importSigningKey(privateKey.export({type:"pkcs8",format:"der"}).toString("base64"));
    assert.equal(key.x,issuer);
    upstream={...store,...crypto,key};
  }
  for(const p of Object.keys(keys)) {
    for(const v of ["normal","missing","disabled","limited","ingress"]) await test(p,v);
    if(federated) for(const v of ["wrong","malformed","unsupported","legacy-present"]) await test(p,v);
  }
  const kind=federated?" federated catalog binding requests with ":" isolated Worker requests with ";
  console.log("Verified "+checked+kind+(upstream?"ShipKey 5f0f7d6":"synthetic")+" signatures and revocations.");
}
main().catch(e=>{console.error(e);process.exitCode=1});
