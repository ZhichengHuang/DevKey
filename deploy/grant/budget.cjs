// Extend the real Rust client + Native Shell scenario with two independent
// client keys and a separate implementation of the signed request format.
const assert=require("node:assert/strict");
const {generateKeyPairSync,randomBytes,sign}=require("node:crypto");
const {execFileSync}=require("node:child_process");

module.exports=async function({db,stats,post,b64,hash,site,owner,target,session_hash,
  generation,audience,wire,signature,cli,calls}){
  const session_id=b64(Buffer.from(hash("devkey.session.label.v1\0",site,"\0",
    Buffer.from(session_hash,"base64url")),"base64url").subarray(0,16));
  const base=hash(["devkey.stream.resource.v1",site,audience,"demo",target.issuer,JSON.stringify(wire)].join("\0"));
  const prepare=async(cents=150,services=[target.provider],status=200)=>{
    const pair=generateKeyPairSync("ec",{namedCurve:"prime256v1"});
    const public_key=pair.publicKey.export({format:"der",type:"spki"}).subarray(-65).toString("base64");
    const device=hash(["devkey.cloud.client.v1",site,public_key].join("\0"));
    const secret=b64(randomBytes(32)),ticket=hash(["devkey.stream.pickup.v1",site,secret].join("\0"));
    const issued=Math.floor(Date.now()/1000);
    const {model,text,max_tokens}=generation;
    const details=cents===null?{}:{details:{spend:{limitUsd:cents/100,services}}};
    const claim={owner,device,ticket,issued,target,generation:{model,text,max_tokens,...details}};
    const canonical=["",cents,"-",services.join(",")].join("\n");
    const resource=cents===null?base:hash(["devkey.stream.resource.v2",base,canonical].join("\0"));
    const msg=["devkey.stream.request.v1",site,owner,device,ticket,issued,resource].join("\n");
    const enrollment=JSON.stringify({site,owner,device,public_key});
    for(const op of ["enroll","enable-text"]){
      const sql=execFileSync(cli,[op,site,owner,device],{input:enrollment,encoding:"utf8"});
      assert.equal((await db.prepare(sql).first()).device,device);
    }
    const req={claim,public_key,signature:sign("sha256",Buffer.from(msg),pair.privateKey).toString("base64")};
    await post("streams/request",req,false,status);
    if(status!==200){
      assert.equal(await db.prepare("SELECT ticket FROM review_requests WHERE ticket=?").bind(ticket).first(),null);
      return;
    }
    const approve=async(allow,expected)=>{
      const intent=allow?"approve-paid-once":"deny";
      const proof=signature(["devkey.stream.decision.v1",intent,session_id,msg].join("\n"));
      await post("streams/decide",{claim,approve:allow,session_id,signature:proof},true,expected);
    };
    return {approve,ticket,collect:()=>post("streams/collect",{claim,secret},false)};
  };

  for(const [cents,services] of [[null],[0],[99],[151],[150,[]],[150,["ark"]],[150,["xai","ark"]]]){
    await prepare(cents,services,403);
  }
  const one=await prepare(),two=await prepare(),waiting=await prepare(100);
  await one.approve(true,200);
  await two.approve(true,200);
  // An older issuer cannot transition the row without reserving first.
  await assert.rejects(db.prepare("UPDATE review_requests SET state='spent' WHERE ticket=?").bind(one.ticket).run(),/Required reservation/);
  const results=await Promise.all([one.collect(),two.collect()]);
  assert.deepEqual(results.map(r=>r.status).sort(),[200,403]);
  assert.equal(calls(),2);
  const remaining=results[0].status===403?one:two;
  const check=async()=>{
    const {utc_day,...totals}=await db.prepare(stats).first();
    assert(Number.isSafeInteger(utc_day));
    assert.deepEqual(totals,{min_cents:100,max_cents:150,daily_cents:300,
      reserved_cents:300,reservations:2,remaining_cents:0});
    assert.deepEqual(await db.prepare("SELECT redeeming,deadline FROM review_budget").first(),{redeeming:null,deadline:null});
  };
  await check();
  await prepare(100,undefined,403);
  await waiting.approve(true,403);
  await waiting.approve(false,200);
  assert.equal((await remaining.collect()).status,403);
  assert.equal((await db.prepare("SELECT state FROM review_requests WHERE ticket=?").bind(remaining.ticket).first()).state,"approved");
  await check();
  // Simulate yesterday, a backwards clock, and trigger drift in this disposable D1 only.
  await db.prepare("UPDATE review_budget SET utc_day=unixepoch()/86400+1").run();
  assert.equal(await db.prepare(stats).first(),null);
  assert.equal((await remaining.collect()).status,403);
  await db.prepare("UPDATE review_budget SET utc_day=unixepoch()/86400-1").run();
  assert.equal((await db.prepare(stats).first()).remaining_cents,300);
  assert.equal((await remaining.collect()).status,200);
  assert.equal((await db.prepare(stats).first()).reserved_cents,150);
  const drift=await prepare();
  await drift.approve(true,200);
  await db.prepare("DROP TRIGGER review_budget_spend").run();
  await db.prepare("CREATE TRIGGER review_budget_spend AFTER UPDATE OF used_cents ON review_budget BEGIN SELECT 1; END").run();
  assert.equal(await db.prepare(stats).first(),null);
  assert.equal((await drift.collect()).status,403);
  assert.equal(calls(),3);
  console.log("Verified site-wide declaration limits, concurrent independent clients and atomic D1 redemption.");
};
