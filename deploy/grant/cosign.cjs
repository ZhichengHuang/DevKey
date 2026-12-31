// Local only. Owner uses the actual Native Shell review fixture. The second
// account and each client have separate ephemeral P-256 keys.
const assert=require("node:assert/strict");
const {generateKeyPairSync,sign,randomBytes}=require("node:crypto");
const {execFileSync}=require("node:child_process");
module.exports=async({cli,ui,db,site,target,owner,resource,receive,secret,session_id,b64,hash,signature,phonePost,audience,calls})=>{
  const all=(...fields)=>hash(fields.join("\0"));
  const now=()=>Math.floor(Date.now()/1000);
  const keys=()=>{
    const k=generateKeyPairSync("ec",{namedCurve:"prime256v1"});
    const pub=k.publicKey.export({format:"der",type:"spki"}).subarray(-65).toString("base64");
    return {pub,sign:text=>sign("sha256",Buffer.from(text),k.privateKey).toString("base64")};
  };
  const member=keys(),raw=randomBytes(32),bearer=b64(raw),timestamp=now();
  const session_hash=hash("devkey.session.secret.v1\0",site,"\0",raw);
  const label=b64(Buffer.from(hash("devkey.session.label.v1\0",site,"\0",Buffer.from(session_hash,"base64url")),"base64url").subarray(0,16));
  const {account_id:id}=await phonePost("session",{public_key:member.pub,enroll:true,session_hash,timestamp,
    signature:member.sign(["devkey.session.v1",site,"enroll",member.pub,session_hash,timestamp].join("\n"))},true);
  assert.notEqual(id,owner);
  const change=async(action,account,...role)=>{
    const sql=execFileSync(cli,["team-"+action,resource,account,...role],{
      input:JSON.stringify({site,target,owner:account}),encoding:"utf8"});
    assert.deepEqual(await db.prepare(sql).first(),{resource,owner:account,scope:role.at(-1)});
  };
  const install=async mode=>{
    const sql=execFileSync(cli,[mode],{encoding:"utf8"});
    for(const s of sql.trim().split(/\n(?=CREATE )/))await db.prepare(s).run();
  };
  const call=async(path,body,session,status=200)=>{
    const headers={"content-type":"application/json","cf-connecting-ip":"192.0.2."+(path==="next"?51:path==="decide"?52:53)};
    if(session)headers.authorization="Bearer "+session;
    const res=await receive(site+"/v1/grants/"+path,{method:"POST",headers,body:JSON.stringify(body)});
    assert.equal(res.status,status,path);
    if(status!==200){assert(!res.body.includes("sk1."));return}
    return JSON.parse(res.body);
  };
  async function fixture(){
    const client=keys(),device=all("devkey.cloud.client.v1",site,client.pub);
    await db.prepare("INSERT INTO devices(owner,device,public_key) VALUES(?,?,?)").bind(id,device,client.pub).run();
    await change("add",id,"member",device);
    const key=b64(randomBytes(32)),ticket=all("devkey.cloud.pickup.v1",site,key),issued=now()-1;
    const claim={owner:id,device,ticket,issued,target};
    const message=["devkey.cloud.catalog.request.v1",site,id,device,ticket,issued,resource].join("\n");
    const proof={claim,public_key:client.pub,signature:client.sign(message)};
    const decision={claim,approve:true,session_id:label,signature:member.sign(["devkey.cloud.catalog.decision.v1","approve",label,message].join("\n"))};
    const offer={claim,reviewer:owner,session_id};
    const vote=endorse=>({offer,endorse,signature:signature(["devkey.cloud.catalog.cosign.v1",endorse?"endorse":"deny",owner,session_id,message].join("\n"))});
    return {claim,offer,vote,request:status=>call("request",proof,null,status),
      lookup:(who=secret,status)=>call("next",{cosign_ticket:ticket},who,status),
      own:status=>call("next",{ticket},bearer,status),
      decide:status=>call("decide",decision,bearer,status),
      collect:()=>call("collect",{claim,secret:key})};
  }
  await install("team-schema");
  await change("add",owner,"owner");
  const first=await fixture();
  await first.request(403);
  await install("team-cosign-schema");
  await first.request();
  await first.own(403);
  await first.decide(403);
  await first.lookup(bearer,403);
  await call("next",{ticket:first.claim.ticket},secret,403);
  await call("next",{cosign_ticket:first.claim.ticket,ticket:first.claim.ticket},secret,403);
  const offer=await first.lookup();
  assert.deepEqual(offer,first.offer);
  const output=execFileSync(ui,["account::grants::tests::cosign::with_worker","--exact","--ignored","--nocapture"],
    {encoding:"utf8",timeout:30000,env:{...process.env,DEVKEY_TEST_COSIGN:JSON.stringify(offer)}});
  const vote=JSON.parse(output.match(/TEST_COSIGN=(.+)/)[1]);
  await call("decide",{...vote,endorse:false},secret,403);
  await call("decide",vote,bearer,403);
  await call("decide",{...vote,offer:{...offer,claim:{...offer.claim,generation:null}}},secret,403);
  assert.equal((await call("decide",vote,secret)).state,"endorsed");
  await call("decide",vote,secret,403);
  assert.deepEqual(await first.own(),first.claim);
  assert.equal((await first.collect()).state,"pending");
  const denied=await fixture();
  await denied.request();
  assert.equal((await call("decide",denied.vote(false),secret)).state,"denied");
  await denied.decide(403);
  assert.equal((await denied.collect()).state,"denied");
  const read=async(token,status)=>{
    const response=await receive(audience,{headers:{authorization:"Bearer "+token,"cf-connecting-ip":"192.0.2.79"}});
    assert.equal(response.status,status);
    assert(!response.body.includes("synthetic"));
    assert(now()<JSON.parse(Buffer.from(token.split(".")[1],"base64url")).exp);
  };
  async function issue(f){
    if(!f){
      f=await fixture();
      await f.request();
      assert.deepEqual(await f.lookup(),f.offer);
      assert.equal((await call("decide",f.vote(true),secret)).state,"endorsed");
    }
    assert.equal((await f.decide()).state,"approved");
    const token=await f.collect();
    assert(token.startsWith("sk1."));
    await read(token,200);
    return {token,device:f.claim.device};
  }
  const one=await issue(first);
  await change("remove",id,"member",one.device);
  await read(one.token,403);
  const two=await issue();
  const waiting=await fixture();
  await waiting.request();
  await call("decide",waiting.vote(true),secret);
  const entries=[{account:owner,role:"owner"},...[denied.claim.device,two.device,waiting.claim.device]
    .map(device=>({account:id,role:"member",device}))];
  const plan=require("./offboard.cjs")({cli,db,site,target,resource},owner,"dual",entries);
  await plan.check({endorsed_collected:1,endorsed_pending:1});
  await plan.remove();
  await change("add",owner,"owner");
  assert.equal((await waiting.collect()).state,"denied");
  await waiting.decide(403);
  await read(two.token,403);
  console.log("Verified owner departure invalidates endorsed pending and collected grants after reassignment.");
  const expires=now()+42;
  await db.prepare("UPDATE sessions SET expires=? WHERE owner=?").bind(expires,owner).run();
  const three=await issue();
  assert.equal(JSON.parse(Buffer.from(three.token.split(".")[1],"base64url")).exp,expires);
  const pending=await fixture();
  await pending.request();
  await call("decide",pending.vote(true),secret);
  await phonePost("logout",{});
  await pending.decide(403);
  assert.equal((await pending.collect()).state,"denied");
  await read(three.token,403);
  assert.equal(calls(),3);
  console.log("Verified Native Shell owner endorsement, separate member approval and live revocation by either account.");
};
