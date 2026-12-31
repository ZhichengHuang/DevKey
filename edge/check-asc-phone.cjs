// The only inbound credential is a P-256 approval for this one registered app.
const assert=require("node:assert/strict");
const {generateKeyPairSync,randomBytes,randomUUID,sign}=require("node:crypto");
const {readFileSync}=require("node:fs");
const {fixture,host,id,bundleId,apple,url,token}=require("./check-asc.cjs");
const path="/v1/phone-asc",address="https://"+host+path;
const target=["asc-v1","demo",host,id,bundleId,"POST",path,"GET",apple,"60s"].join("|");
const hex=()=>randomBytes(32).toString("hex");
const now=()=>Math.floor(Date.now()/1000);
let checked=0;
async function run(mode,input){
  const key=generateKeyPairSync("ec",{namedCurve:"P-256"});
  const point=input?.registration.approver??key.publicKey.export({type:"spki",format:"der"}).subarray(-65).toString("base64");
  const binding=input?.registration.binding??hex();
  if(input)assert.equal(input.registration.resource,target);
  function proof(resource=target,overrides={},domain="devkey.edge.asc.v1"){
    const claim={binding,id:randomUUID(),digest:hex(),deadline:now()+57,...overrides};
    const msg=[domain,binding,claim.digest,claim.id,claim.deadline,resource].join("\n");
    return {claim,signature:sign("sha256",Buffer.from(msg),key.privateKey).toString("base64")};
  }
  await fixture(".",mode,async({mf,db,count,setMode})=>{
    for(const sql of readFileSync(__dirname+"/migrations/0001_phone.sql","utf8").replace(/^--.*$/gm,"").split(";")){
      if(sql.trim())await db.prepare(sql).run();
    }
    async function send(p,to=address,more={},method="POST"){
      const headers={"content-type":"application/json","cf-connecting-ip":"192.0.2.1",...more};
      const res=await mf.dispatchFetch(to,{method,headers,body:method==="POST"?JSON.stringify(p):undefined});
      const text=await res.text();
      assert.equal(res.headers.get("cache-control"),"no-store");
      for(const k of ["location","set-cookie","authorization","x-upstream"])assert(!res.headers.has(k));
      if(res.status===200)assert.deepEqual(JSON.parse(text),{request_id:p.claim.id,appId:id,bundleId});
      else assert(["denied","unavailable","not found","invalid request"].includes(text));
      checked++;
      return res.status;
    }
    const p=input?.proof??proof();
    const enable=()=>db.prepare("UPDATE phone_access SET enabled=1").run();
    assert.equal(await send(p),403);
    await db.prepare("INSERT INTO phone_access(binding,resource,approver) VALUES(?,?,?)").bind(binding,target,point).run();
    assert.equal(await send(p),403);
    await enable();
    assert.equal(await send(p,url,{authorization:"Bearer "+token()},"GET"),404);
    assert.equal(await send(p,address+"?test"),404);
    assert.equal(await send(p,address.replace("phone-asc","phone-models")),404);
    assert.equal(await send(p,address,{authorization:"Bearer "+token()}),400);
    assert.equal(await send({...p,extra:true}),403);
    for(const edit of [{deadline:p.claim.deadline-1},{binding:hex()},{digest:hex()},{id:randomUUID()}])
      assert.equal(await send({...p,claim:{...p.claim,...edit}}),403);
    if(!input){
      for(const resource of [target.replace("demo","prod"),target.replace(bundleId,"other.app"),
          target.replaceAll(id,"456"),target.replace(host,"other.example.com"),target.replace("GET","PUT")])
        assert.equal(await send(proof(resource)),403);
      assert.equal(await send(proof(target,{},"devkey.edge.models.v1")),403);
      for(const deadline of [now(),now()+120])assert.equal(await send(proof(target,{deadline})),403);
    }
    assert.equal(count(),0);
    assert.deepEqual((await Promise.all([send(p),send(p)])).sort(),[200,403]);
    assert.equal(await send(p),403);
    assert.equal(count(),1);
    if(input)return;
    for(const [name,status] of [["mismatch",502],["other-app",502],["provider",502],["disable-phone",403]]){
      setMode(name);
      const next=proof(),before=count();
      assert.equal(await send(next),status);
      await enable();
      assert.equal(await send(next),403);
      assert.equal(count(),before+1);
    }
    assert.equal((await db.prepare("SELECT COUNT(*) AS n FROM phone_used").first()).n,5);
  });
}
(async()=>{
  if(process.argv[2]==="--fixture") {
    await run("phone-individual",JSON.parse(readFileSync(0,"utf8")));
    console.log("Verified paired Mac and phone App Store Connect approval in packaged Wasm.");
  } else {
    for(const v of ["phone-individual","phone-team"])await run(v);
    console.log("Verified "+checked+" isolated App Store Connect phone requests with P-256 and D1.");
  }
})().catch(e=>{console.error(e);process.exitCode=1});
