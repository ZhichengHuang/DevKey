// Independent platform and device signatures. All keys belong to this
// throwaway workerd fixture. A real platform assertion is never accepted.
const assert=require("node:assert/strict");
const {generateKeyPairSync,createECDH,createPrivateKey,sign,randomBytes}=require("node:crypto");
const {execFileSync}=require("node:child_process");

module.exports=({site,owner,resource,b64,hash,cli,oauth})=>{
  const raw=Buffer.alloc(32,9),ec=createECDH("prime256v1");
  ec.setPrivateKey(raw);
  const pt=ec.getPublicKey();
  const privateKey=createPrivateKey({format:"jwk",key:{
    kty:"EC",crv:"P-256",x:b64(pt.subarray(1,33)),y:b64(pt.subarray(33)),d:b64(raw)
  }});
  const pub=pt.toString("base64"),device=hash("devkey.cloud.client.v1\0",site,"\0",pub);
  const platform=generateKeyPairSync("ed25519");
  const policy={issuer:"https://issuer.example.org",tenant_id:"tenant-A",subject:"build/job",
    kid:"test-key",alg:"EdDSA",public_key:platform.publicKey.export({format:"jwk"}).x,owner,device,resource};
  const aud=site+"/v1/grants/request";
  function issue(jti,changes={},headers={},key=platform.privateKey){
    const now=Math.floor(Date.now()/1000);
    const head=b64(JSON.stringify({alg:policy.alg,kid:policy.kid,typ:"oauth-wag+jwt",...headers}));
    const claims=b64(JSON.stringify({iss:policy.issuer,sub:policy.subject,tenant_id:policy.tenant_id,
      aud,jti,iat:now-1,nbf:now-1,exp:now+180,...changes}));
    const text=head+"."+claims;
    return text+"."+b64(sign(null,Buffer.from(text),key));
  }
  const assertion=issue("real-fixture");
  async function install(db){
    await db.prepare(execFileSync(cli,["workload-schema"],{encoding:"utf8"})).run();
  }
  async function check(receive,db,request){
    assert(request.assertion===assertion);
    const headers={"content-type":"application/json","cf-connecting-ip":"192.0.2.43"};
    const post=async(value,url=aud)=>{
      const r=await receive(url,{method:"POST",headers,body:JSON.stringify(value)});
      assert(!r.body.includes("oauth-wag")&&!r.body.includes("tenant-A")&&!r.body.includes(assertion));
      return r.status;
    };
    const proof=(jwt)=>{
      const claim={...request.claim,ticket:b64(randomBytes(32))};
      const text=["devkey.cloud.catalog.request.v1",site,owner,device,claim.ticket,claim.issued,resource].join("\n");
      const message=jwt?["devkey.catalog.workload.v1",hash("devkey.wag.jwt.v1\0",jwt),text].join("\n"):text;
      return {claim,public_key:pub,signature:sign("sha256",Buffer.from(message),privateKey).toString("base64"),assertion:jwt};
    };
    assert.equal(await post(proof()),403);
    assert.equal(await post(proof(),site+"/v1/grants/window-request"),404);
    assert.equal(await post(proof(),site+"/v1/streams/request"),404);
    assert.equal(await post({...request,assertion:issue("swapped")}),403);
    for(const invalid of [
      issue("wrong-tenant",{tenant_id:"tenant-B"}),issue("wrong-sub",{sub:"build/other"}),
      issue("wrong-aud",{aud:[aud,site]}),issue("wrong-iss",{iss:"https://other.example.org"}),
      issue("wrong-key",{},{},generateKeyPairSync("ed25519").privateKey),
      issue("wrong-kid",{},{kid:"another"}),issue("wrong-type",{},{typ:"JWT"}),
      issue("unexpected",{},{jku:"https://other.example.org/keys"}),
      issue("expired",{exp:1}),issue("future",{nbf:4102444800}),issue("long",{exp:4102444800})
    ])assert.equal(await post(proof(invalid)),403);
    assert.equal((await db.prepare("SELECT COUNT(*) n FROM catalog_workloads").first()).n,0);
    await db.prepare("UPDATE devices SET revoked=1").run();
    assert.equal(await post(request),403);
    await db.prepare("UPDATE devices SET revoked=0").run();
    assert.equal((await db.prepare("SELECT COUNT(*) n FROM catalog_workloads").first()).n,0);
    const race=issue("same-jti");
    const result=await Promise.all([post(proof(race)),post(proof(race))]);
    assert.deepEqual(result.sort(),[200,403]);
    // Expire only the catalog row, to distinguish replay rejection from
    // rejection by the existing per-device cooldown.
    await db.prepare("UPDATE catalog_grants SET issued=unixepoch()-181,expires=unixepoch()-1").run();
    assert.equal(await post(proof(issue("same-jti",{aud:[aud]}))),403);
    assert.equal((await db.prepare("SELECT COUNT(*) n FROM catalog_workloads").first()).n,1);
  }
  async function beforeCollect(receive,db,body){
    // Simulate loss of the approved workload binding. The same pickup must
    // fail before token issuance and not mutate the pending transition.
    const id=hash(["devkey.wag.replay.v1",policy.issuer,policy.tenant_id,"real-fixture"].join("\0"));
    const row=await db.prepare("SELECT binding FROM catalog_workloads WHERE replay=?").bind(id).first();
    await db.prepare("UPDATE catalog_workloads SET binding=? WHERE replay=?").bind(b64(randomBytes(32)),id).run();
    const r=await receive(site+"/v1/grants/collect",{method:"POST",body,
      headers:{"content-type":"application/json","cf-connecting-ip":"192.0.2.43"}});
    assert.equal(r.status,403);
    assert.equal((await db.prepare("SELECT state FROM catalog_grants").first()).state,"approved");
    await db.prepare("UPDATE catalog_workloads SET binding=? WHERE replay=?").bind(row.binding,id).run();
  }
  if(oauth)return {install,beforeCollect,...require("./oauth.cjs")({site,resource,issue,privateKey,pub,policy,b64,hash})};
  return {assertion,install,check,beforeCollect,bindings:{GRANT_STATE:"catalog-wag-test",GRANT_WAG:JSON.stringify(policy)}};
};
