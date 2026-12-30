// Synthetic Native Shell phone -> packaged account Worker -> isolated D1.
// Run with enrollment disabled, without an invitation table.
"use strict";
const assert=require("node:assert/strict");
const {spawn}=require("node:child_process");
const {randomBytes,generateKeyPairSync}=require("node:crypto");
const {createInterface}=require("node:readline");
const {once}=require("node:events");

module.exports=async function({textResource,ui,db,site,owner,resource,otherSession,receive,secret,session_id,b64,hash,signature}){
  const sibling=await otherSession(false),foreign=await otherSession(true);
  const other=(await db.prepare("SELECT id FROM accounts WHERE id<>?").bind(owner).first()).id;
  const nonce=()=>b64(randomBytes(32));
  async function post(body,status=200,session=secret,path="clients"){
    const headers={"cf-connecting-ip":"192.0.2.120","content-type":"application/json"};
    if(session)headers.authorization="Bearer "+session;
    const r=await receive(site+(path==="paid"?"/v1/streams/clients":"/v1/grants/"+path),{method:"POST",body:JSON.stringify(body),headers});
    assert.equal(r.status,status,path+" "+body.client_action+" expected "+status+", got "+r.status);
    if(status!==200){
      assert(!r.body.includes(owner)&&!r.body.includes("device"));
      return;
    }
    const reply=JSON.parse(r.body);
    assert.equal(reply.owner,owner);
    assert.equal(reply.session_id,session_id);
    assert.equal(reply.resource,path==="paid"?textResource:resource);
    assert.equal(reply.nonce,body.nonce);
    assert(!r.body.includes("public_key"));
    return reply;
  }
  const list={client_action:"list",after:"",nonce:nonce()};
  for(const path of ["enroll","invite"])await post({},404,secret,path);
  await post(list,403,"");
  await post(list,403,foreign);
  await post(["list","",nonce()],403);
  await post({...list,owner:other},403);
  await post({...list,nonce:""},403);
  await post({...list,after:nonce()},403);
  assert.deepEqual((await post(list)).clients,[]);
  const records=new Map();
  for(let i=0;i<6;i++){
    const key=generateKeyPairSync("ec",{namedCurve:"prime256v1"}).publicKey
      .export({format:"der",type:"spki"}).subarray(-65).toString("base64");
    records.set(hash("devkey.cloud.client.v1\0",site,"\0",key),key);
  }
  const [outside,...ids]=[...records.keys()].sort(),last=ids.at(-1);
  const insert="INSERT INTO devices(owner,device,public_key,revoked) VALUES(?,?,?,?)";
  for(const id of ids)await db.prepare(insert).bind(owner,id,records.get(id),Number(id===ids[0])).run();
  for(const id of [outside,last])await db.prepare(insert).bind(other,id,records.get(id),0).run();
  const inspect={client_action:"inspect",device:last,nonce:nonce()};
  await post({...list,after:outside},403);
  await post({...inspect,device:outside},403);
  await post(inspect,403,foreign);
  const setKey="UPDATE devices SET public_key=? WHERE owner=? AND device=?";
  await db.prepare(setKey).bind(records.get(outside),owner,last).run();
  await post(inspect,403);
  await db.prepare(setKey).bind(records.get(last),owner,last).run();
  const schema=require("node:fs").readFileSync(require("node:path").resolve(__dirname,"../../cloud/review-schema.sql"),"utf8");
  for(const statement of schema.replace(/^--.*$/gm,"").trim().split(/\n(?=CREATE )/))await db.prepare(statement).run();
  const enable="INSERT INTO review_access(owner,device,enabled) VALUES(?,?,1)";
  for(const [user,device] of [[owner,last],[owner,ids[1]],[other,last]])await db.prepare(enable).bind(user,device).run();
  const paid=(body,status=200,token=secret)=>post(body,status,token,"paid");
  await paid(list,403,foreign);
  await paid(inspect,403,"");
  await paid({...inspect,device:outside},403);
  const page=await paid(list);
  assert.deepEqual(page.clients.map(c=>c.text_access),["not_granted","enabled","not_granted","not_granted"]);
  assert.equal(page.scope,"paid_text");
  assert.equal((await post(inspect)).clients[0].text_access,undefined);
  const phone=spawn(ui,["account::invitations::tests::clients::paid_client_with_worker",
    "--exact","--ignored","--nocapture"],{env:{...process.env,DEVKEY_TEST_CLIENT_ID:last},
    stdio:["pipe","pipe","ignore"],timeout:30000});
  const finished=once(phone,"close"),actions=[],seen=new Set();
  try{
    for await(const line of createInterface({input:phone.stdout})){
      if(!line.startsWith("POST_PAID="))continue;
      const q=JSON.parse(line.slice("POST_PAID=".length));
      actions.push(q.client_action);
      assert(!seen.has(q.nonce));seen.add(q.nonce);
      if(q.client_action==="disable_text"){
        assert.equal(q.device,last);
        await paid(q,403,foreign);
        await paid(q,403,sibling);
        await post(q,403);
        await post({...q,client_action:"revoke",resource},403);
        for(const patch of [{device:ids[1]},{resource},{nonce:nonce()},{owner:other},{signature:""},{client_action:"revoke"}])
          await paid({...q,...patch},403);
        for(const [domain,issued] of [["revoke-all-routes",q.issued],["disable-paid-text",q.issued-90],["disable-paid-text",q.issued+90]]){
          const proof=signature(["devkey.cloud.client."+domain+".v1",site,owner,session_id,textResource,last,q.nonce,issued].join("\n"));
          await paid({...q,issued,signature:proof},403);
        }
        await db.prepare("CREATE TRIGGER extra AFTER UPDATE ON review_access BEGIN UPDATE devices SET revoked=1; END").run();
        await paid(q,403);
        await db.prepare("DROP TRIGGER extra").run();
      }
      const r=await paid(q);
      if(q.client_action==="disable_text"){
        assert.equal(r.kind,"text_disabled");
        assert.deepEqual(r.clients,[{device:last,revoked:false,text_access:"disabled"}]);
        await paid(q,403);
      }
      phone.stdin.write(JSON.stringify(r)+"\n");
    }
    assert.equal((await finished)[0],0);
    assert.deepEqual(actions,["list","list","inspect","disable_text","inspect","list","list"]);
  }finally{
    phone.stdin.end();
    if(phone.exitCode===null)phone.kill();
  }
  for(const [user,id,value] of [[owner,last,0],[owner,ids[1],1],[other,last,1]]){
    assert.equal(await db.prepare("SELECT enabled FROM review_access WHERE owner=? AND device=?").bind(user,id).first("enabled"),value);
  }
  assert.deepEqual((await post(inspect)).clients,[{device:last,revoked:false}]);
  console.log("Verified separate iPhone paid permission disable, signed scope and independent D1 readback.");
  const pin="dc1-"+hash(["devkey.cloud.client.v1",resource,owner,last,""].join("\0"));
  const child=spawn(ui,["account::invitations::tests::clients::account_client_with_worker",
    "--exact","--ignored","--nocapture"],{env:{...process.env,DEVKEY_TEST_CLIENT_ID:last,
      DEVKEY_TEST_DEVICE_PIN:pin},stdio:["pipe","pipe","ignore"],timeout:20000});
  const done=once(child,"close"),steps=[];
  let revoked=false;
  try{
    for await(const line of createInterface({input:child.stdout})){
      if(!line.startsWith("POST_CLIENT="))continue;
      const q=JSON.parse(line.slice("POST_CLIENT=".length));
      const action=q.client_action;
      steps.push(action);
      if(action==="revoke"){
        assert.equal(q.device,last);
        await post(q,403,sibling);
        await post(q,403,foreign);
        for(const patch of [{device:ids[2]},{nonce:nonce()},{resource:nonce()},{owner:other},{signature:""},{unknown:true}]){
          await post({...q,...patch},403);
        }
        for(const issued of [q.issued-90,q.issued+90]){
          const proof=signature(["devkey.cloud.client.revoke-all-routes.v1",site,owner,session_id,
            resource,last,q.nonce,issued].join("\n"));
          await post({...q,issued,signature:proof},403);
        }
      }
      const r=await post(q);
      if(action==="revoke"){
        await post(q,403);
        revoked=true;
      }
      const first=action==="list"&&!q.after;
      if(action==="list")assert.equal(q.after,first?"":ids[3]);
      assert.equal(r.more,first);
      assert.deepEqual(r.clients,(first?ids.slice(0,4):[last]).map(device=>({
        device,revoked:device===ids[0]||(device===last&&revoked)
      })));
      child.stdin.write(JSON.stringify(r)+"\n");
    }
    assert.equal((await done)[0],0);
    assert.deepEqual(steps,["list","list","inspect","revoke","list","list"]);
  }finally{
    child.stdin.end();
    if(child.exitCode===null)child.kill();
  }
  // Disabling the account permanently invalidates even a previously live session.
  await db.prepare("UPDATE accounts SET disabled=1 WHERE id=?").bind(owner).run();
  await post(list,403);
  await db.prepare("UPDATE accounts SET disabled=0 WHERE id=?").bind(owner).run();
  await post(list,403);
  const changed=await db.prepare("SELECT owner,device FROM devices WHERE revoked=1 ORDER BY device").all();
  assert.deepEqual(changed.results,[ids[0],last].map(device=>({owner,device})));
  console.log("Verified account-wide iPhone client management without invitations and isolated signed revocation.");
};
