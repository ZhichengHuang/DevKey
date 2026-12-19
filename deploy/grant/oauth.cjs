// Disposable issuer, enrolled device and local D1 only. Never print a credential.
const assert=require("node:assert/strict");
const {sign,randomBytes}=require("node:crypto");

module.exports=({site,resource,issue,privateKey,pub,policy,b64,hash})=>{
  const endpoint=site+"/oauth/token",aud=site+"/v1/grants/request";
  const grant_type="urn:ietf:params:oauth:grant-type:jwt-bearer";
  const form=assertion=>new URLSearchParams({grant_type,resource:aud,assertion}).toString();
  const assertion=issue("real-fixture",{aud:endpoint});
  const headers={"content-type":"application/x-www-form-urlencoded","cf-connecting-ip":"192.0.2.44"};
  let active,used=false,exchanged=false;
  async function exchange(receive,db,body){
    assert(!exchanged&&body.toString()===form(assertion));
    exchanged=true;
    const meta=await receive(site+"/.well-known/oauth-authorization-server",{});
    assert.equal(JSON.parse(meta.body).token_endpoint,endpoint);
    const descriptor=await receive(site+"/.well-known/oauth-protected-resource/v1/grants/request",{});
    assert.equal(JSON.parse(descriptor.body).resource,aud);
    async function post(value){
      const reply=await receive(endpoint,{method:"POST",headers,body:value});
      assert(!reply.body.includes(assertion));
      return reply;
    }
    for(const [input,code] of [[form(assertion)+"&assertion=x","invalid_request"],
      [form(assertion).replace("jwt-bearer","unknown"),"unsupported_grant_type"],
      [form(assertion).replace("request","collect"),"invalid_target"],
      [form(issue("direct")),"invalid_grant"],[form(issue("wrong",{aud:endpoint,sub:"other"})),"invalid_grant"]]){
      const r=await post(input);
      assert.equal(r.status,400);
      assert.equal(JSON.parse(r.body).error,code);
    }
    await db.prepare("UPDATE devices SET revoked=1").run();
    assert.equal((await post(body)).status,400);
    await db.prepare("UPDATE devices SET revoked=0").run();
    const two=await Promise.all([post(body),post(body)]);
    assert.deepEqual(two.map(r=>r.status).sort(),[200,400]);
    const reply=two.find(r=>r.status===200),token=JSON.parse(reply.body);
    assert.equal(token.token_type,"Bearer");
    assert(token.expires_in>0&&token.expires_in<=180);
    active=token.access_token;
    assert(/^dkw1\.[A-Za-z0-9_-]{43}$/.test(active));
    const rows=(await db.prepare("SELECT * FROM catalog_workloads").all()).results;
    assert.equal(rows.length,1);
    assert(!JSON.stringify(rows).includes(active)&&!JSON.stringify(rows).includes(assertion));
    assert.equal((await db.prepare("SELECT COUNT(*) n FROM catalog_grants").first()).n,0);
    return reply;
  }
  async function submit(receive,db,body,authorization){
    assert(!used&&exchanged&&authorization==="Bearer "+active);
    used=true;
    const request=JSON.parse(body);
    assert(!request.assertion&&!body.includes(active));
    const proof=token=>{
      const claim={...request.claim,ticket:b64(randomBytes(32))};
      const text=["devkey.cloud.catalog.request.v1",site,claim.owner,claim.device,claim.ticket,claim.issued,resource].join("\n");
      const message=token?["devkey.catalog.oauth.v1",hash("devkey.oauth.token.v1\0",token),text].join("\n"):text;
      return JSON.stringify({claim,public_key:pub,signature:sign("sha256",Buffer.from(message),privateKey).toString("base64")});
    };
    const post=(value,token=active)=>receive(aud,{method:"POST",body:value,headers:{
      "content-type":"application/json","cf-connecting-ip":"192.0.2.44",...(token?{authorization:"Bearer "+token}:{})}});
    assert.equal((await post(body,null)).status,403);
    assert.equal((await post(proof(null))).status,403);
    assert.equal((await post(body,"dkw1."+b64(randomBytes(32)))).status,403);
    assert.equal((await post(JSON.stringify({...request,assertion}))).status,403);
    await db.prepare("UPDATE devices SET revoked=1").run();
    assert.equal((await post(body)).status,403);
    await db.prepare("UPDATE devices SET revoked=0").run();
    const row=await db.prepare("SELECT retain_until FROM catalog_workloads").first();
    await db.prepare("UPDATE catalog_workloads SET retain_until=unixepoch()-1").run();
    assert.equal((await post(body)).status,403);
    await db.prepare("UPDATE catalog_workloads SET retain_until=?").bind(row.retain_until).run();
    const pair=await Promise.all([post(body),post(body)]);
    assert.deepEqual(pair.map(r=>r.status).sort(),[200,403]);
    // Remove cooldown as a reason for refusal, then test a new ticket
    // signed by the same test device with the already consumed token.
    const pending=await db.prepare("SELECT issued,expires FROM catalog_grants").first();
    await db.prepare("UPDATE catalog_grants SET issued=unixepoch()-181,expires=unixepoch()-1").run();
    assert.equal((await post(proof(active))).status,403);
    await db.prepare("UPDATE catalog_grants SET issued=?,expires=?").bind(pending.issued,pending.expires).run();
    return pair.find(r=>r.status===200);
  }
  return {exchange,submit,assertion,enrollment:{site,owner:policy.owner,device:policy.device,public_key:pub},
    bindings:{GRANT_STATE:"catalog-oauth-test",GRANT_WAG:JSON.stringify(policy)}};
};
