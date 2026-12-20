// Native Shell UI -> local compiled Worker -> fresh CLI -> same UI.
// Synthetic credentials only. Never print the child pipe or the clipboard.
"use strict";
const assert=require("node:assert/strict");
const {spawn}=require("node:child_process");
const {randomBytes,generateKeyPairSync}=require("node:crypto");
const {createInterface}=require("node:readline");
const {once}=require("node:events");

module.exports=async function({ui,db,site,owner,target,resource,invitation,otherSession,receive,secret,session_id,b64,hash}){
  const sibling=await otherSession(false),foreign=await otherSession(true);
  async function post(body,status=200,session=secret,forward=null){
    const headers={"cf-connecting-ip":"192.0.2.17","content-type":"application/json"};
    if(session)headers.authorization="Bearer "+session;
    const r=await receive(site+"/v1/grants/invite",{method:"POST",body:JSON.stringify(body),headers});
    assert.equal(r.status,status);
    if(status!==200){
      assert(!r.body.includes(owner)&&!r.body.includes("device"));
      return;
    }
    const data=JSON.parse(r.body);
    assert.equal(data.owner,owner);
    assert.equal(data.session_id,session_id);
    if("active_for" in body){
      assert.deepEqual(Object.keys(data).sort(),["active","nonce","owner","resource","session_id"]);
      assert.equal(data.resource,resource);
      assert.equal(data.nonce,body.nonce);
      if(forward)forward(r.body.toString("utf8"));
      return data.active;
    }
    assert.deepEqual(data.target,target);
    if(forward)forward(r.body.toString("utf8"));
    if("devices_after" in body){
      assert(r.body.length<=2048);
      assert.equal(data.devices_after,body.devices_after);
      assert(data.devices.every(row=>Object.keys(row).sort().join(",")==="device,expires,invite,issued,state"));
      return data;
    }
    return data.current;
  }
  await post({},403,foreign);
  await post({},403,"");
  await post({lookup:b64(randomBytes(32))},403);
  const first={devices_after:""};
  await post(first,403,foreign);
  await post({devices_after:"invalid"},403);
  assert.deepEqual((await post(first)).devices,[]);
  const inspect=()=>({active_for:resource,nonce:b64(randomBytes(32))});
  await post(inspect(),403,foreign);
  await post({...inspect(),active_for:b64(randomBytes(32))},403);
  await post({...inspect(),nonce:"invalid"},403);
  await post({...inspect(),extra:1},403);
  assert.equal(await post(inspect()),0);
  let code,invite,head,cursor;
  const transcript=[];
  async function act(step,device="",pin=""){
    const child=spawn(ui,["account::invitations::tests::invitation_with_worker","--exact","--ignored","--nocapture"],
      {env:{...process.env,DEVKEY_TEST_INVITE_STEP:step,DEVKEY_TEST_INVITE_DEVICE:device,DEVKEY_TEST_DEVICE_PIN:pin},
       stdio:["pipe","pipe","ignore"],timeout:15000});
    const done=once(child,"close");
    const changes=[];
    try{
      for await(const line of createInterface({input:child.stdout})){
        if(line.startsWith("TEST_HANDOFF=")){
          assert(step==="issue"&&!code);
          code=line.slice("TEST_HANDOFF=".length);
          continue;
        }
        if(!line.startsWith("POST_INVITE="))continue;
        if(pin)assert(!line.includes(pin));
        const q=JSON.parse(line.slice("POST_INVITE=".length));
        if("active_for" in q){
          const count=await post(q,200,secret,raw=>child.stdin.write(raw+"\n"));
          assert.equal(count,step==="stale"?4:0);
          changes.push("inspect");
          continue;
        }
        if(step==="stale"){
          if(!q.change){
            assert.deepEqual(q,{});
            await post(q,200,secret,raw=>child.stdin.write(raw+"\n"));
            changes.push("open");
          }else{
            assert.deepEqual(q.change,{create_checked:4});
            // Exercise a live state change between phone review and INSERT.
            const update=flag=>db.prepare("UPDATE devices SET revoked=? WHERE owner=? AND device=?").bind(flag,owner,device).run();
            await update(1);
            assert.equal(await post(inspect()),3);
            await post(q,403);
            assert.equal(await db.prepare("SELECT 1 FROM catalog_invites WHERE invite=?").bind(q.invite).first(),null);
            await update(0);
            child.stdin.write("DENIED\n");
            changes.push("stale");
          }
          continue;
        }
        if(q.change){
          if(typeof q.change==="object"){
            assert.deepEqual(q.change,{create_checked:0});
            await post({...q,change:"create"},403);
            await post({...q,change:{create_checked:1}},403);
          }
          assert.equal(q.resource,resource);
          assert.equal(q.device,device);
          await post(q,403,sibling);
          await post({...q,signature:""},403);
          await post({...q,issued:q.issued-60},403);
          await post({...q,device:b64(randomBytes(32))},403);
          await post({...q,extra:1},403);
        }
        let row;
        const current=await post(q,200,secret,raw=>{row=raw});
        if("devices_after" in q){
          assert.equal(step,"revoke");
          if(!q.devices_after){
            assert.equal(current.more,true);
            assert.deepEqual(current.devices.map(r=>r.invite),head);
            assert(current.devices.some(r=>r.state==="revoked"));
            cursor=current.devices.at(-1).invite;
          }else{
            assert.equal(q.devices_after,cursor);
            assert.equal(current.more,false);
            assert.deepEqual(current.devices.map(r=>r.device),[device]);
          }
          transcript.push(row);
          changes.push("browse");
          child.stdin.write(row+"\n");
          continue;
        }
        if(step==="revoke"&&!q.change&&!q.lookup){
          assert(head.includes(current.invite));
          assert.notEqual(current.device,device);
          assert.equal(current.state,"used");
          changes.push("open");
          child.stdin.write(row+"\n");
          continue;
        }
        const verb=q.change?.create_checked===0?"create":q.change;
        const state=({cancel:"cancelled",create:"pending",revoke:"revoked"})[verb]||
          (step==="issue"?"pending":"used");
        assert.equal(current.state,state);
        if(verb==="create")invite=q.invite;
        assert.equal(current.invite,invite||invitation.invite);
        assert.equal(current.device,device);
        if(q.change)await post(q,403);
        changes.push(verb||(q.lookup?"lookup":"open"));
        transcript.push(JSON.stringify(q),row);
        child.stdin.write(row+"\n");
      }
      assert.equal((await done)[0],0);
      assert.deepEqual(changes,step==="stale"?["open","inspect","stale"]:step==="issue"?["open","cancel","inspect","create"]:["open","browse","browse","lookup","revoke"]);
    }finally{
      child.stdin.end();
      if(child.exitCode===null)child.kill();
    }
  }
  await act("issue");
  assert.equal((await db.prepare(invitation.check).first()).state,"cancelled");
  assert(code&&/^dk1\.[\w-]{43}\.[\w-]{43}$/.test(code));
  const [,binding,seed]=code.split(".");
  assert(/^[\w-]{43}$/.test(invite));
  assert.equal(binding,hash("devkey.invitation.v1\0",owner,"\0",resource,"\0",invite));
  assert(transcript.every(line=>!line.includes(seed)));
  const check="SELECT state,device FROM catalog_invites WHERE invite='"+invite+"'";
  assert.equal((await post({lookup:invite})).state,"pending");
  return {seed,code:code+"\n",check,withdraw:async (device,pin)=>{
    const redeemed=await post({lookup:invite});
    assert.equal(redeemed.device,device);
    // Four same-second invitations occupy page one. Add two more
    // unrelated records to detect a missing owner or resource condition.
    while(Math.floor(Date.now()/1000)<=redeemed.issued)await new Promise(r=>setTimeout(r,50));
    const at=Math.floor(Date.now()/1000);
    const other=(await db.prepare("SELECT id FROM accounts WHERE id<>? LIMIT 1").bind(owner).first()).id;
    head=[];
    for(let i=0;i<6;i++){
      const who=i===4?other:owner;
      const scope=i===5?b64(randomBytes(32)):resource;
      const key=generateKeyPairSync("ed25519").publicKey.export({format:"jwk"}).x;
      const publicKey=generateKeyPairSync("ec",{namedCurve:"prime256v1"}).publicKey.export({format:"der",type:"spki"}).subarray(-65).toString("base64");
      const id=hash("devkey.cloud.client.v1\0",site,"\0",publicKey);
      await db.prepare("INSERT INTO devices(owner,device,public_key,revoked) VALUES (?,?,?,?)")
        .bind(who,id,publicKey,Number(i===2)).run();
      await db.prepare("INSERT INTO catalog_invites(owner,resource,invite,issued,expires,state,device,redemption) VALUES(?,?,?,?,?,'used',?,?)")
        .bind(who,scope,key,at,at+600,id,b64(randomBytes(32))).run();
      if(i<4)head.push(key);
      else {
        await post({devices_after:key},403);
        await post({lookup:key},403);
      }
    }
    head.sort().reverse();
    assert.equal(pin,"dc1-"+hash(["devkey.cloud.client.v1",resource,owner,device,""].join("\0")));
    await act("stale",device);
    assert.equal(await post(inspect()),4);
    console.log("Verified invitation count isolation, signed review and atomic refusal after a device change.");
    await act("revoke",device,pin);
    assert.equal(await post(inspect()),3);
    console.log("Verified local fingerprint filtering across invitation pages before revocation.");
    const last=await post({devices_after:cursor});
    assert.equal(last.devices[0].state,"revoked");
    assert.equal(last.devices[0].device,device);
    const again=await post(first);
    assert.equal(again.devices.filter(r=>r.state==="used").length,3);
    assert.deepEqual(again.devices.map(r=>r.invite),head);
    console.log("Verified paged device history, tied timestamps, account and route isolation and older device revocation.");
    assert.equal((await post({lookup:invite})).state,"revoked");
    assert(transcript.every(line=>!line.includes(seed)));
  }};
};
