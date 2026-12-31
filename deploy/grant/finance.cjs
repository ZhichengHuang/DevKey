// Two different synthetic account keys, signed by separate executions of
// the actual Native Shell UI fixture. No network other than local workerd.
const assert=require("node:assert/strict");
const {createECDH,createPrivateKey,sign}=require("node:crypto");
const {spawnSync,execFileSync}=require("node:child_process");

module.exports=({site,b64,hash,ui,cli})=>{
  const d=Buffer.alloc(32,9),ec=createECDH("prime256v1");
  ec.setPrivateKey(d);
  const point=ec.getPublicKey(),public_key=point.toString("base64");
  const key=createPrivateKey({format:"jwk",key:{kty:"EC",crv:"P-256",d:b64(d),x:b64(point.subarray(1,33)),y:b64(point.subarray(33))}});
  const owner=hash("devkey.account.v1\0",site,"\0",point);
  const raw=Buffer.alloc(32,3),token=b64(raw);
  const session_hash=hash("devkey.session.secret.v1\0",site,"\0",raw);
  const sql=op=>execFileSync(cli,[op],{encoding:"utf8"}).trim();
  let handoff;
  const press=(body,action)=>{
    const result=spawnSync(ui,["account::grants::tests::finance::with_worker","--exact","--ignored","--nocapture"],{
      timeout:12000,encoding:"utf8",env:{...process.env,DEVKEY_TEST_FINANCE:JSON.stringify(body),
        ...(action?{DEVKEY_TEST_FINANCE_OWNER:action,DEVKEY_TEST_FINANCE_LINK:handoff}:{})}});
    assert.equal(result.status,0,"phone finance screen failed");
    if(!action)handoff=result.stdout.match(/TEST_HANDOFF=(.+)/)[1];
    return JSON.parse(result.stdout.match(/TEST_FINANCE=(.+)/)[1]);
  };
  return {
    owner,token,
    async install(db){
      for(const s of sql("finance-schema").split(/\n(?=ALTER |CREATE )/))await db.prepare(s).run();
      assert.equal(await db.prepare(sql("budget-status")).first(),null);
      assert.equal((await db.prepare(sql("finance-status")).first()).remaining_cents,300);
    },
    async approve({db,post,data,scenario,calls}){
      const timestamp=Math.floor(Date.now()/1000);
      const msg=["devkey.session.v1",site,"enroll",public_key,session_hash,timestamp].join("\n");
      const signature=sign("sha256",Buffer.from(msg),key).toString("base64");
      await post("session",{timestamp,session_hash,enroll:true,public_key,signature},false,200);
      const c=data.claim;
      const lookup={finance_ticket:c.ticket},decide="streams/decide",next="streams/next";
      const ownerPost=(path,body,status)=>post(path,body,true,status,token);
      await ownerPost(next,lookup,403);
      await ownerPost(next,{ticket:c.ticket},403);
      const member=JSON.parse((await post(next,{ticket:c.ticket},true,200)).body);
      assert.deepEqual(member,{claim:c,finance_reviewer:owner});
      const consent=press(member);
      const pin=execFileSync(cli,["cloud-pin",c.owner,c.device],{
        input:JSON.stringify({site,target:c.target}),encoding:"utf8",timeout:4000
      }).trim();
      const until=Number(handoff.split("/")[5]),now=Math.floor(Date.now()/1000);
      assert(Number.isSafeInteger(until)&&until>now&&until<=now+60&&until<=c.issued+180);
      const client=hash(["devkey.finance.lookup.client.v1",site,owner,c.ticket,pin].join("\0"));
      const account=hash(["devkey.finance.lookup.owner.v1",site,owner,c.ticket,c.issued,until,client].join("\0"));
      assert.equal(handoff,'devkey-pair://finance/v1/'+[c.issued,until,c.ticket,client,account].join('/'));
      for(const changed of [undefined,c.owner,b64(Buffer.alloc(32,12))]){
        await post(decide,{...consent,finance_reviewer:changed},true,403);
      }
      await ownerPost(decide,consent,403);
      await post(decide,consent,true,200);
      await post(decide,consent,true,403);
      const query={ticket:c.ticket,device:c.device,issued:c.issued,withdraw:false};
      const status=async()=>JSON.parse((await post("streams/status",query,true,200)).body).state;
      assert.equal(await status(),"awaiting_owner");
      const waiting=JSON.parse((await post("streams/collect",data,false,200)).body);
      assert.deepEqual(waiting,{ticket:c.ticket,state:"pending"});
      await post(next,lookup,true,403);
      await ownerPost(next,{...lookup,extra:true},403);
      const reply=await ownerPost(next,lookup,200),offer=JSON.parse(reply.body);
      const row=await db.prepare("SELECT finance,approved_until,details,resource FROM review_requests").first();
      assert.equal(row.details,null);
      assert.deepEqual(JSON.parse(row.finance),offer.summary);
      assert.equal(offer.until,row.approved_until);
      assert.deepEqual(offer.summary,{reviewer:owner,claim:{ticket:c.ticket,issued:c.issued,owner:c.owner,device:c.device,target:c.target},
        commitment:row.resource,cents:150,model:c.generation.model,max_tokens:c.generation.max_tokens});
      for(const field of [data.secret,c.generation.text,c.generation.details.title,"estimateUsd","approval_session"]){
        assert(!reply.body.includes(field));
      }
      assert.equal(calls(),0);
      const vote=press(offer,scenario==="deny"?"deny":"approve");
      await post(decide,vote,true,403);
      await ownerPost(decide,{...vote,endorse:!vote.endorse},403);
      for(const delta of [{cents:100},{max_tokens:31},{model:"new-model"},{commitment:c.ticket}]){
        await ownerPost(decide,{...vote,offer:{...offer,summary:{...offer.summary,...delta}}},403);
      }
      if(scenario==="retire"){
        await post("streams/status",{...query,withdraw:true},true,200);
        await ownerPost(decide,vote,403);
        await ownerPost(next,lookup,403);
        assert.equal(await status(),"denied");
        return query;
      }
      const ack=JSON.parse((await ownerPost(decide,vote,200)).body);
      assert.deepEqual(ack,{ticket:c.ticket,state:scenario==="deny"?"denied":"released"});
      await ownerPost(decide,vote,403);
      await ownerPost(next,lookup,403);
      assert.equal(await status(),scenario==="deny"?"denied":"released");
      if(scenario==="xai")console.log("Verified short-lived finance handoff with independently pinned owner lookup.");
      await ownerPost("streams/status",query,403);
      if(scenario==="withdraw"){
        assert.equal(JSON.parse((await post("streams/status",{...query,withdraw:true},true,200)).body).state,"withdrawn");
      }
      if(scenario==="logout")await ownerPost("logout",{},200);
      if(scenario==="device")await db.prepare("UPDATE accounts SET disabled=1 WHERE id=?").bind(owner).run();
      if(scenario==="device"||scenario==="logout")assert.equal(await status(),"inactive");
      if(scenario==="expired")await db.prepare("DROP TRIGGER review_finance_required").run();
      assert.equal(calls(),0);
      return query;
    }
  };
};
