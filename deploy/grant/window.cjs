// All identities and credentials here are disposable, synthetic fixtures.
// The child pipe contains only the phone's scoped, signed public requests.
"use strict";
const assert=require("node:assert/strict");
const {spawn,execFileSync}=require("node:child_process");
const {createInterface}=require("node:readline");
const {once}=require("node:events");

module.exports=async function({cli,ui,db,site,owner,target,resource,invitation,otherSession,receive,secret,session_id,b64,hash}){
  const schema=execFileSync(cli,["window-schema"],{encoding:"utf8"});
  await db.prepare(schema).run();
  const sibling=await otherSession(false),foreign=await otherSession(true);
  let device,opened,first,proof,uses=0;
  const post=async(path,q,session)=>{
    const headers={"cf-connecting-ip":"192.0.2.20","content-type":"application/json"};
    if(session)headers.authorization="Bearer "+session;
    return receive(site+"/v1/grants/"+path,{method:"POST",headers,body:JSON.stringify(q)});
  };
  const reject=async(path,q,token)=>{
    const r=await post(path,q,token);
    assert.equal(r.status,403);
    assert(!r.body.includes("sk1.")&&!r.body.includes(device));
  };
  const state=()=>db.prepare("SELECT opened,closed,uses,ticket FROM catalog_windows WHERE owner=? AND device=? AND resource=?")
    .bind(owner,device,resource).first();
  async function listUnclaimed(token){
    const q={unclaimed_nonce:b64(require("node:crypto").randomBytes(32)),position:{direction:"first"}};
    const reply=await post("next",q,token);
    assert.equal(reply.status,200);
    const data=JSON.parse(reply.body);
    assert.equal(data.unclaimed_nonce,q.unclaimed_nonce);
    assert.equal(data.owner,owner);
    assert.deepEqual(data.target,target);
    assert.equal(data.more,false);
    if(token===secret)assert.equal(data.session_id,session_id);
    return data.entries;
  }
  async function sign(step){
    const pin=execFileSync(cli,["cloud-pin",owner,device],{
      input:JSON.stringify({site,target}),encoding:"utf8",timeout:4000
    }).trim();
    assert.equal(pin,"dc1-"+hash(["devkey.cloud.client.v1",resource,owner,device,""].join("\0")));
    const proc=spawn(ui,["account::invitations::tests::invitation_with_worker","--exact","--ignored","--nocapture"],
      {env:{...process.env,DEVKEY_TEST_DEVICE_PIN:pin,DEVKEY_TEST_INVITE_STEP:step,DEVKEY_TEST_INVITE_DEVICE:device,DEVKEY_TEST_USES:String(uses)},stdio:["pipe","pipe","ignore"],timeout:15000});
    const done=once(proc,"close");
    const expected=step==="open"?["initial","page","detail","status","signature"]:["initial","status","signature"];
    try{
      for await(const line of createInterface({input:proc.stdout})){
        if(!line.startsWith("POST_INVITE="))continue;
        const q=JSON.parse(line.slice("POST_INVITE=".length));
        assert(!line.includes(pin));
        const phase=expected.shift();
        assert(phase);
        if(phase==="initial")assert.deepEqual(q,{});
        if(phase==="page")assert.deepEqual(q,{devices_after:""});
        if(phase==="detail")assert.deepEqual(q,{lookup:invitation.invite});
        if(phase==="status"){
          assert.deepEqual(q,{window_for:invitation.invite,device});
          await reject("invite",q,foreign);
        }
        if(phase==="signature"){
          assert.deepEqual(q.change,step==="open"?"open":{stop:opened});
          assert.equal(q.resource,resource);
          assert.equal(q.device,device);
          await reject("invite",q,sibling);
          await reject("invite",{...q,signature:""},secret);
          await reject("invite",{...q,change:"revoke"},secret);
          if(step==="open"){opened=q.issued;first=q}
        }
        const result=await post("invite",q,secret);
        assert.equal(result.status,200);
        const data=JSON.parse(result.body);
        assert.equal(data.owner,owner);
        assert.equal(data.session_id,session_id);
        if(phase==="page"){
          assert.deepEqual(data.devices.map(r=>r.device),[device]);
          assert.deepEqual(data.target,target);
        }else if(phase==="initial"||phase==="detail"){
          assert.equal(data.current.device,device);
          assert.deepEqual(data.target,target);
        }else{
          assert.equal(data.device,device);
          assert.equal(data.invite,invitation.invite);
          assert.equal(data.resource,resource);
          assert.equal(data.opened,(step==="open")===(phase==="signature")?opened:0);
          assert.equal(data.uses,phase==="status"&&step==="stop"?uses:0);
        }
        if(phase==="signature")await reject("invite",q,secret);
        proc.stdin.write(result.body.toString("utf8")+"\n");
      }
      assert.equal((await done)[0],0);
      assert.equal(expected.length,0);
    }finally{
      proc.stdin.end();
      if(proc.exitCode===null)proc.kill();
    }
  }
  const request="window-request";
  let statusProof;
  return {
    async open(id){
      device=id;
      await sign("open");
      console.log("Verified CLI fingerprint and local invitation selection before window approval.");
      assert.deepEqual(await state(),{opened,closed:0,uses:0,ticket:null});
      console.log("Verified phone confirmation, session binding and window signature separation.");
    },
    async inspect(q){
      const path="window-status";
      const before=await state();
      assert.equal(q.owner,owner);assert.equal(q.device,device);assert.equal(q.resource,resource);
      const message=["devkey.catalog.window.status.v1",owner,device,resource,q.issued,q.nonce].join("\n");
      const binding=hash("devkey.catalog.window.snapshot.v1\0",message);
      let reply;
      const check=async()=>{
        reply=await post(path,q);
        assert.equal(reply.status,200);
        const data=JSON.parse(reply.body);
        assert.equal(data.binding,binding);
        assert.deepEqual(Object.keys(data).sort(),["at","binding","busy_until","opened","uses"]);
        return data;
      };
      if(!statusProof){
        await reject(path,q,secret);
        await reject(request,q);
        await reject("request",q);
        for(const bad of [Object.values(q),{...q,signature:""},{...q,nonce:owner},{...q,device:owner},
          {...q,resource:owner},{...q,owner:device},{...q,issued:q.issued+1},{...q,other:true}])
          await reject(path,bad);
        await db.prepare("UPDATE devices SET revoked=1").run();
        await reject(path,q);
        await db.prepare("UPDATE devices SET revoked=0").run();
        await db.prepare("UPDATE sessions SET revoked=1").run();
        assert.equal((await check()).opened,0);
        await db.prepare("UPDATE sessions SET revoked=0").run();
        await db.prepare("UPDATE catalog_windows SET uses=2").run();
        assert.equal((await check()).uses,2);
        await db.prepare("UPDATE catalog_windows SET uses=0").run();
      }
      statusProof=q;
      const view=await check();
      assert.equal(view.opened,before.closed?0:opened);
      assert.equal(view.uses,before.closed?0:uses);
      assert.deepEqual(await state(),before);
      return reply;
    },
    async issue(q){
      proof=q;
      await reject("window-status",q);
      const c=q.claim;
      assert.equal(c.device,device);
      assert(c.issued>=opened);
      await reject("request",q);
      await reject(request,{...q,signature:""});
      await reject(request,{...q,claim:{...c,generation:null}});
      await reject(request,{...q,claim:{...c,target:{...c.target,environment:"other"}}});
      if("opened" in q){
        assert.equal(q.opened,opened);
        assert.equal(q.uses,uses);
        await reject(request,{...q,uses:1});
        await reject(request,{...q,opened:opened-1});
        const {opened:_,uses:__,...legacy}=q;
        await reject(request,legacy);
        // A still-live replacement or a different non-exhausted budget
        // must fail the atomic update even though the signature is valid.
        await db.prepare("UPDATE catalog_windows SET opened=opened-1").run();
        await reject(request,q);
        await db.prepare("UPDATE catalog_windows SET opened=opened+1,uses=1").run();
        await reject(request,q);
        assert.deepEqual(await state(),{opened,closed:0,uses:1,ticket:null});
        await db.prepare("UPDATE catalog_windows SET uses=0").run();
        console.log("Verified snapshot-bound window and quota checks before spending.");
      }
      // Perturb the isolated database, restoring each condition before
      // the next case. Every refused request must leave the budget intact.
      if(!uses)for(const [sql,restore] of [
        ["UPDATE catalog_windows SET uses=2","UPDATE catalog_windows SET uses=0"],
        ["UPDATE catalog_windows SET opened=unixepoch()-300","UPDATE catalog_windows SET opened="+opened],
        ["UPDATE catalog_windows SET closed=opened","UPDATE catalog_windows SET closed=0"],
        ["UPDATE sessions SET revoked=1","UPDATE sessions SET revoked=0"],
        ["UPDATE devices SET revoked=1","UPDATE devices SET revoked=0"],
        ["UPDATE accounts SET disabled=1","UPDATE accounts SET disabled=0"]
      ]){
        await db.prepare(sql).run();await reject(request,q);await db.prepare(restore).run();
        if(sql.includes("accounts")){
          // The disable_sessions trigger intentionally survives reenabling
          // an account. Verify this too, then reset only our synthetic DB.
          await reject(request,q);
          await db.prepare("UPDATE sessions SET revoked=0").run();
        }
        assert.equal((await state()).uses,0);
      }
      const replies=await Promise.all([post(request,q),post(request,q)]);
      assert.deepEqual(replies.map(x=>x.status).sort(),[200,403]);
      const reply=replies.find(x=>x.status===200);
      assert.deepEqual(JSON.parse(reply.body),{ticket:c.ticket,state:"approved"});
      const saved=await state();
      assert.equal(saved.uses,++uses);assert.equal(saved.ticket,c.ticket);
      const pending=await listUnclaimed(secret);
      assert.equal(pending.length,1);
      const {approved_until}=pending[0];
      assert(approved_until>c.issued&&approved_until<=opened+300);
      assert.deepEqual(pending,[{ticket:c.ticket,device,issued:c.issued,approved_until}]);
      assert.deepEqual(await listUnclaimed(sibling),[]);
      const snapshot=await post("window-status",statusProof);
      assert.equal(snapshot.status,200);
      const budget=JSON.parse(snapshot.body);
      assert.equal(budget.uses,uses);assert.equal(budget.busy_until,c.issued+180);
      assert.deepEqual(await state(),saved);
      const msg=["devkey.cloud.catalog.request.v1",site,owner,c.device,c.ticket,c.issued,resource].join("\n");
      const short=hash("devkey.cloud.check.v1\0",msg);
      if(uses===1)console.log("Verified concurrent window redemption, expiry, budget and revoked identities.");
      else console.log("Verified second signed request after the real three-minute cooldown.");
      return {reply,code:short.slice(0,6)+"-"+short.slice(6,12)};
    },
    async stop(){
      await sign("stop");
      assert((await state()).closed>=opened);
      await reject("invite",first,secret);
      await reject(request,proof);
      const r=await db.prepare("SELECT state,approval_session,approved_until FROM catalog_grants WHERE owner=?").bind(owner).first();
      assert.deepEqual(r,{state:"denied",approval_session:null,approved_until:null});
      assert.deepEqual(await listUnclaimed(secret),[]);
      console.log("Verified unclaimed window visibility, session isolation and unchanged budget.");
      console.log("Verified signed early stop and retirement of the live catalog ticket.");
    }
  };
};
