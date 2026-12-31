// Real local account Worker, ephemeral keys and the operator CLI's exact SQL.
const assert=require("node:assert/strict");
const {generateKeyPairSync,sign,randomBytes,createHash}=require("node:crypto");
const {execFileSync}=require("node:child_process");

module.exports=async ({cli,db,site,target,owner,resource,receive,secret,b64,hash})=>{
  const sql=(action,id,...role)=>execFileSync(cli,["team-"+action,resource,id,...role],{
    input:JSON.stringify({site,target,owner:id}),encoding:"utf8",timeout:5000
  }).trim();
  async function change(action,id,...role){
    const scope=role.at(-1);
    const result=await db.prepare(sql(action,id,...role)).first();
    assert.deepEqual(result,{resource,owner:id,scope});
    assert.equal((await db.prepare(sql("check",id,...role)).first()).assigned,Number(action==="add"));
  }
  async function audit(assignments,ok=true){
    const input=JSON.stringify({version:1,site,target,assignments});
    const pin=createHash("sha256").update(input).digest("hex");
    const query=execFileSync(cli,["team-audit",resource,pin],{input,encoding:"utf8"});
    const snapshot=await db.prepare(query).all();
    const verify=()=>execFileSync(cli,["team-verify",resource,pin],{
      input:JSON.stringify([snapshot]),encoding:"utf8",stdio:["pipe","pipe","pipe"]});
    if(ok)assert.equal(verify().trim(),"Verified team snapshot. assignments="+assignments.length);
    else assert.throws(verify);
    return snapshot.results[0];
  }
  const call=async (path,data,bearer,status=200)=>{
    const headers={"content-type":"application/json","cf-connecting-ip":"192.0.2.78"};
    if(bearer)headers.authorization="Bearer "+bearer;
    const res=await receive(site+"/v1/"+path,{method:"POST",headers,body:JSON.stringify(data)});
    assert.equal(res.status,status,path);
    if(status!==200){assert(!res.body.includes("sk1."));return}
    return JSON.parse(res.body);
  };
  const keys=()=>{
    const pair=generateKeyPairSync("ec",{namedCurve:"prime256v1"});
    const raw=pair.publicKey.export({format:"der",type:"spki"}).subarray(-65);
    return {pub:raw.toString("base64"),sign:(...parts)=>sign("sha256",Buffer.from(parts.join("\n")),pair.privateKey).toString("base64")};
  };
  const now=()=>Math.floor(Date.now()/1000);
  const other=keys(),session=randomBytes(32),bearer=b64(session),timestamp=now();
  const session_hash=hash("devkey.session.secret.v1\0",site,"\0",session);
  const session_id=b64(Buffer.from(hash("devkey.session.label.v1\0",site,"\0",Buffer.from(session_hash,"base64url")),"base64url").subarray(0,16));
  const user=await call("session",{enroll:true,timestamp,session_hash,public_key:other.pub,
    signature:other.sign("devkey.session.v1",site,"enroll",other.pub,session_hash,timestamp)});
  const id=user.account_id;
  assert.notEqual(id,owner);
  async function fixture(){
    const client=keys(),device=hash("devkey.cloud.client.v1\0",site,"\0",client.pub);
    await db.prepare("INSERT INTO devices(owner,device,public_key) VALUES(?,?,?)").bind(id,device,client.pub).run();
    const key=b64(randomBytes(32)),ticket=hash("devkey.cloud.pickup.v1\0",site,"\0",key);
    const issued=now()-1,claim={owner:id,device,ticket,issued,target};
    const msg=["devkey.cloud.catalog.request.v1",site,id,device,ticket,issued,resource];
    const proof={claim,public_key:client.pub,signature:client.sign(...msg)};
    const decision={claim,approve:true,session_id,signature:other.sign("devkey.cloud.catalog.decision.v1","approve",session_id,...msg)};
    return {device,claim,add:()=>change("add",id,"member",device),remove:()=>change("remove",id,"member",device),
      request:status=>call("grants/request",proof,null,status),
      decide:(status,who=bearer)=>call("grants/decide",decision,who,status),
      collect:status=>call("grants/collect",{claim,secret:key},null,status)};
  }
  for(const path of ["streams/request","grants/enroll","grants/invite","grants/window-request","grants/clients"])
    await call(path,{},null,404);
  const a=await fixture(),b=await fixture(),c=await fixture();
  await a.request(503); // Missing optional schema cannot grant access.
  const schema=execFileSync(cli,["team-schema"],{encoding:"utf8"});
  const statements=schema.trim().split(/\n(?=CREATE )/);
  for(const statement of statements)await db.prepare(statement).run();
  const removal=statements.find(s=>s.startsWith("CREATE TRIGGER catalog_team_remove "));
  const tamper=async()=>{
    await db.prepare("DROP TRIGGER catalog_team_remove").run();
    await db.prepare("CREATE TRIGGER catalog_team_remove AFTER DELETE ON catalog_team BEGIN SELECT 1; END").run();
  };
  const repair=async()=>{
    await db.prepare("DROP TRIGGER catalog_team_remove").run();
    await db.prepare(removal).run();
  };
  const member=client=>({account:id,role:"member",device:client.device});
  const depart=(account,entries)=>require("./offboard.cjs")({cli,db,site,target,resource},account,"single",entries);
  await audit([]);
  await a.request(403);
  await a.add();
  await audit([member(a)]);
  const swapped=await audit([member(b)],false);
  assert.equal(swapped.unexpected,1);
  assert.equal(swapped.missing,1);
  await tamper();
  assert.equal((await audit([member(a)],false)).schema_ok,0);
  await a.request(403);
  assert.equal(await db.prepare(sql("remove",id,"member",a.device)).first(),null);
  assert.equal(await db.prepare(sql("add",id,"member",b.device)).first(),null);
  assert.equal(await db.prepare(sql("check",id,"member",a.device)).first(),null);
  await repair();
  await audit([member(a)]);
  await assert.rejects(db.prepare(sql("add",id,"owner")).run());
  await b.request(403);
  await a.request();
  await call("grants/next",{ticket:a.claim.ticket},secret,403);
  await a.decide(403,secret);
  await a.remove();
  await a.add();
  await a.decide(403);
  await a.request(403); // Reassignment cannot revive the old ticket.
  await b.add();
  await b.request();
  assert.deepEqual(await call("grants/next",{},bearer),b.claim);
  await tamper();
  await b.decide(403);
  await repair();
  assert.equal((await b.decide()).state,"approved");
  await tamper();
  await b.collect(403);
  await repair();
  await audit([member(a),member(b)]);
  const d=await fixture(),e=await fixture();
  await d.add();await d.request();
  await e.add();await e.request();await e.decide();
  assert((await e.collect()).startsWith("sk1."));
  const peer={account:owner,role:"owner"};
  await change("add",owner,"owner");
  const plan=depart(id,[member(a),member(b),member(d),member(e),peer]);
  await plan.check({own_pending:1,own_approved:1,own_collected:1});
  await tamper();await plan.blocked();await repair();
  await a.remove();await c.add();
  await plan.blocked(); // Same count, different device. No partial removal.
  await audit([member(c),member(b),member(d),member(e),peer]);
  await c.remove();await a.add();
  await plan.remove();
  await audit([peer]);
  assert.equal((await d.collect()).state,"denied");
  assert.equal((await db.prepare("SELECT approved_until FROM catalog_grants WHERE ticket=?").bind(e.claim.ticket).first()).approved_until,null);
  await change("remove",owner,"owner");
  console.log("Verified atomic team departure across four devices, roster drift and unrelated owner preservation.");
  await c.request(403);
  assert.deepEqual(await b.collect(),{ticket:b.claim.ticket,state:"denied"});
  await b.add();
  assert.deepEqual(await b.collect(),{ticket:b.claim.ticket,state:"denied"});
  await b.remove();
  await change("add",id,"owner");
  await assert.rejects(db.prepare(sql("add",id,"member",c.device)).run());
  await audit([{account:id,role:"owner"}]);
  await c.request();
  await c.decide();
  assert((await c.collect()).startsWith("sk1."));
  await change("remove",id,"owner");
  assert.equal((await db.prepare("SELECT approved_until FROM catalog_grants WHERE owner=? AND device=?").bind(id,c.device).first()).approved_until,null);
  await audit([]);
  console.log("Verified team roster swaps and refusal of writes with a replaced D1 removal trigger.");
  return {
    assign:device=>change("add",owner,"member",device),
    async retire(device){
      const plan=depart(owner,[{account:owner,role:"member",device}]);
      await plan.check({own_collected:1});
      await plan.remove();
      await change("add",owner,"member",device);
      const row=await db.prepare("SELECT d.revoked,g.state,g.approved_until FROM devices d JOIN catalog_grants g USING(owner,device) WHERE d.owner=? AND d.device=?").bind(owner,device).first();
      assert.deepEqual(row,{revoked:0,state:"collected",approved_until:null});
    }
  };
};
