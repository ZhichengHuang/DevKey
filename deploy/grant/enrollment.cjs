// Only synthetic identities. Cross-check the Rust CLI and Worker with an
// independent Node signer and a local D1. A real Rust read follows this test.
const assert=require("node:assert/strict");
const {generateKeyPairSync,createPrivateKey,createPublicKey,randomBytes,sign}=require("node:crypto");
const {mkdtempSync,readFileSync,rmSync,realpathSync,statSync}=require("node:fs");
const {join}=require("node:path");
const {tmpdir}=require("node:os");
const {spawnSync}=require("node:child_process");

module.exports=async({cli,db,receive,profile,resource,b64,hash})=>{
  const {owner,site}=profile;
  const tmp=mkdtempSync(join(realpathSync(tmpdir()),"devkey-invites-"));
  const run=(...args)=>spawnSync(cli,args,{input:JSON.stringify(profile),encoding:"utf8",timeout:5000});
  const schema=run("invite-schema");
  assert.equal(schema.status,0);
  await db.prepare(schema.stdout).run();
  let count=0;
  async function issue(){
    const dir=join(tmp,String(++count)),r=run("invite",dir);
    assert.equal(r.status,0);assert.equal(r.stderr,"");
    assert.equal(statSync(dir).mode&0o777,0o700);
    function get(name){
      const f=join(dir,name);
      assert.equal(statSync(f).mode&0o777,0o600);
      return readFileSync(f,"utf8");
    }
    const code=get("invite.code"),[,scope,seed]=code.trim().split(".");
    const activate=get("activate.sql"),check=get("check.sql"),cancel=get("cancel.sql"),revoke=get("revoke.sql");
    for(const s of [activate,check,cancel,revoke,r.stdout])assert(!s.includes(seed));
    const meta=JSON.parse(r.stdout);
    assert.equal(meta.resource,resource);assert.equal(meta.owner,owner);assert.equal(meta.activated,false);
    assert.equal(scope,hash("devkey.invitation.v1\0",owner,"\0",resource,"\0",meta.invite));
    assert.notEqual(run("invite",dir).status,0);
    assert(get("invite.code")===code);
    const row=await db.prepare(activate).first();
    assert.deepEqual(row,{owner,resource,invite:meta.invite,expires:meta.expires});
    assert.equal((await db.prepare(check).first()).state,"pending");
    const signer=createPrivateKey({format:"der",type:"pkcs8",key:Buffer.concat([
      Buffer.from("302e020100300506032b657004220420","hex"),Buffer.from(seed,"base64url")])});
    assert.equal(createPublicKey(signer).export({format:"jwk"}).x,meta.invite);
    return {check,cancel,revoke,code,seed,signer,invite:meta.invite};
  }
  const key=()=>generateKeyPairSync("ec",{namedCurve:"prime256v1"});
  function proof(inv,pair,opts={}){
    const public_key=pair.publicKey.export({format:"der",type:"spki"}).subarray(-65).toString("base64");
    const device=hash("devkey.cloud.client.v1\0",site,"\0",public_key);
    const p={action:inv?"join":"check",owner,device,public_key,resource,issued:Math.floor(Date.now()/1000),
      nonce:b64(randomBytes(32)),invite:inv?.invite||"",authorization:"",...opts};
    const msg=Buffer.from(["devkey.catalog.enrollment.v1",p.action,p.owner,p.resource,p.device,p.issued,p.nonce,p.invite].join("\n"));
    if(inv)p.authorization=b64(sign(null,msg,inv.signer));
    p.signature=sign("sha256",msg,pair.privateKey).toString("base64");
    return p;
  }
  async function post(p,want=403,extra={}){
    const headers={"content-type":"application/json","cf-connecting-ip":"192.0.2.7",...extra};
    const r=await receive(site+"/v1/grants/enroll",{method:"POST",headers,body:JSON.stringify(p)});
    if(want)assert.equal(r.status,want);
    if(r.status===200)assert.deepEqual(JSON.parse(r.body),{nonce:p.nonce,device:p.device,state:p.action==="check"?"active":"joined"});
    else {assert.equal(r.status,403);assert(!/nonce|device|invite|public_key/.test(r.body.toString()))}
    return r.status;
  }
  try{
    const a=key(),b=key(),i=await issue(),one=proof(i,a),two=proof(i,b);
    await post(proof(null,a));
    await post({...one,unknown:true});await post(Object.values(one));
    await post({...one,signature:two.signature});await post({...one,authorization:two.authorization});
    await post({...one,action:"check"});await post(one,403,{authorization:"Bearer invalid"});
    await post(proof(i,a,{issued:one.issued-60}));await post(proof(i,a,{issued:one.issued+900}));
    await post(proof(i,a,{resource:b64(randomBytes(32))}));
    await post(proof(i,a,{owner:b64(randomBytes(32))}));
    await db.prepare("UPDATE accounts SET disabled=1 WHERE id=?").bind(owner).run();
    await post(one);
    await db.prepare("UPDATE accounts SET disabled=0 WHERE id=?").bind(owner).run();
    assert.equal((await db.prepare(i.check).first()).state,"pending");
    // D1 must roll back the invitation if the paired insertion fails.
    await db.prepare("CREATE TRIGGER test_rollback BEFORE INSERT ON devices BEGIN SELECT RAISE(ABORT,'fixture'); END;").run();
    const failed=await receive(site+"/v1/grants/enroll",{method:"POST",headers:{"content-type":"application/json","cf-connecting-ip":"192.0.2.7"},body:JSON.stringify(one)});
    assert.equal(failed.status,503);assert(!failed.body.includes("fixture"));
    await db.prepare("DROP TRIGGER test_rollback").run();
    assert.equal((await db.prepare(i.check).first()).state,"pending");
    const results=await Promise.all([post(one,0),post(two,0)]);
    assert.deepEqual([...results].sort(),[200,403]);
    const winner=results.indexOf(200),pair=[a,b][winner],used=[one,two][winner];
    assert.equal((await db.prepare(i.check).first()).device,used.device);
    assert.equal(await db.prepare(i.cancel).first(),null);
    await post(one);await post(two);await post(proof(null,pair),200);
    const j=await issue();
    await post(proof(j,pair));
    assert.equal(await db.prepare(j.revoke).first(),null);
    assert.equal((await db.prepare(i.revoke).first()).device,used.device);
    assert.equal(await db.prepare(i.revoke).first(),null);
    assert.equal((await db.prepare(i.check).first()).revoked,1);
    await post(proof(j,pair));await post(proof(null,pair));
    assert.equal((await db.prepare(j.check).first()).state,"pending");
    assert.equal((await db.prepare(j.cancel).first()).state,"cancelled");
    await post(proof(j,key()));
    const expired=await issue();
    await db.prepare("UPDATE catalog_invites SET issued=unixepoch()-600,expires=unixepoch() WHERE invite=?").bind(expired.invite).run();
    await post(proof(expired,key()));
    await db.prepare("DELETE FROM devices WHERE owner=?").bind(owner).run();
    await post(used);
    assert.equal((await db.prepare("SELECT COUNT(*) AS n FROM devices").first()).n,0);
    assert.equal((await db.prepare("SELECT COUNT(*) AS n FROM catalog_grants").first()).n,0);
    console.log("Verified invitation isolation, expiry, cancellation, disabled accounts, concurrent redemption and revocation.");
    return await issue();
  }finally{rmSync(tmp,{recursive:true,force:true})}
};
