// Native Shell UI -> local compiled Worker -> fresh CLI -> same UI.
// Synthetic credentials only. Never print the child pipe or the clipboard.
"use strict";
const assert=require("node:assert/strict");
const {spawn}=require("node:child_process");
const {randomBytes}=require("node:crypto");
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
    assert.deepEqual(data.target,target);
    if(forward)forward(r.body.toString("utf8"));
    return data.current;
  }
  await post({},403,foreign);
  await post({},403,"");
  await post({lookup:b64(randomBytes(32))},403);
  let code,invite;
  const transcript=[];
  async function act(step,device=""){
    const child=spawn(ui,["account::invitations::tests::invitation_with_worker","--exact","--ignored","--nocapture"],
      {env:{...process.env,DEVKEY_TEST_INVITE_STEP:step,DEVKEY_TEST_INVITE_DEVICE:device},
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
        const q=JSON.parse(line.slice("POST_INVITE=".length));
        if(q.change){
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
        const state=({cancel:"cancelled",create:"pending",revoke:"revoked"})[q.change]||
          (step==="issue"?"pending":"used");
        assert.equal(current.state,state);
        if(q.change==="create")invite=q.invite;
        assert.equal(current.invite,invite||invitation.invite);
        assert.equal(current.device,device);
        if(q.change)await post(q,403);
        changes.push(q.change||"open");
        transcript.push(JSON.stringify(q),row);
        child.stdin.write(row+"\n");
      }
      assert.equal((await done)[0],0);
      assert.deepEqual(changes,step==="issue"?["open","cancel","create"]:["open","revoke"]);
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
  return {seed,code:code+"\n",check,withdraw:async device=>{
    assert.equal((await post({lookup:invite})).device,device);
    await act("revoke",device);
    assert.equal((await post({lookup:invite})).state,"revoked");
    assert(transcript.every(line=>!line.includes(seed)));
  }};
};
