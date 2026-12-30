// A test-only loopback adapter connects the actual Rust transport to two
// unpacked Workers. The optional live mode runs the gateway and private D1
// verifier as separate workerd services, plus a non-iOS Native Shell test.
// Only synthetic keys and a loopback provider are used.
const assert=require("node:assert/strict");
const {Miniflare,Response,convertV4MiniflareOptions}=require("miniflare");
const {resolve}=require("node:path");
const {readFileSync,readdirSync}=require("node:fs");
const {generateKeyPairSync,randomBytes,sign,createHash}=require("node:crypto");
const {createServer}=require("node:http");
const {spawn,spawnSync,execFileSync}=require("node:child_process");
const {once}=require("node:events");
const b64=bytes=>Buffer.from(bytes).toString("base64url");
const hash=(...parts)=>{const h=createHash("sha256");for(const p of parts)h.update(p);return b64(h.digest())};
const issuer=generateKeyPairSync("ed25519"),signer=generateKeyPairSync("ed25519");
const [accounts,edge,mode]=process.argv.slice(2);
const repeat=mode==="--window-repeat";
const live=mode==="--cosign"||mode==="--codex-link"||repeat||mode==="--window"||mode==="--enrollment"||mode==="--live"||mode==="--reviewed"||mode==="--recovery";
assert(accounts&&edge&&(!mode||live),"pass two verified Worker directories and optional --cosign, --codex-link, --window-repeat, --window, --enrollment, --live, --recovery or --reviewed");
// Match only the non-iOS fixture in phone/src/lib.rs.
function testPhone(){
  const crypto=require("node:crypto"),ec=crypto.createECDH("prime256v1"),d=Buffer.alloc(32,8);
  ec.setPrivateKey(d);
  const pt=ec.getPublicKey();
  const privateKey=crypto.createPrivateKey({format:"jwk",key:{
    kty:"EC",crv:"P-256",x:b64(pt.subarray(1,33)),y:b64(pt.subarray(33)),d:b64(d)
  }});
  return {privateKey,publicKey:crypto.createPublicKey(privateKey)};
}
const phone=live?testPhone():generateKeyPairSync("ec",{namedCurve:"prime256v1"});
const point=phone.publicKey.export({format:"der",type:"spki"}).subarray(-65);
const pub=point.toString("base64");
const site="https://accounts.example.org";
const owner=hash("devkey.account.v1\0",site,"\0",point);
const signature=s=>sign("sha256",Buffer.from(s),phone.privateKey).toString("base64");
const limit=namespace_id=>({namespace_id,simple:{limit:60,period:60}});
function compile(dir,args){
  const output=execFileSync("cargo",[...args,"--offline","--locked","--manifest-path",resolve(__dirname,dir,"Cargo.toml"),
    "--message-format=json"],{encoding:"utf8",timeout:240000,maxBuffer:16*1024*1024});
  const files=output.trim().split("\n").map(line=>JSON.parse(line).executable).filter(Boolean);
  assert.equal(files.length,1);
  return files[0];
}
const ui=live&&compile("../../phone",["test","--lib","--no-run"]);
const cli=live&&compile(".",["build"]);
const worker=(root,bindings,settings)=>({
  modules:[{type:"ESModule",path:resolve(root,"build/index.js")},{type:"CompiledWasm",path:resolve(root,"build/index_bg.wasm")}],
  modulesRoot:resolve(root,"build"),compatibilityDate:"2026-03-01",bindings,...settings
});
async function recoverReceipt(expected,phonePost,paid=false) {
  const child=spawn(ui,["account::grants::tests::unclaimed::recover_and_withdraw_with_worker",
      "--exact","--ignored","--nocapture"],{env:{...process.env,DEVKEY_TEST_UNCLAIMED:paid?"paid-d1":"local-d1"},
      timeout:20000,stdio:["pipe","pipe","inherit"]});
  const done=once(child,"close");
  const lines=require("node:readline").createInterface({input:child.stdout});
  let step=0,verified=false;
  try {
    for await (const line of lines) {
      if(line.includes("TEST_RECOVERED=ok"))verified=true;
      const match=line.match(/TEST_RECEIPT=(next|status) (.+)/);
      if(!match)continue;
      const [,path,raw]=match,req=JSON.parse(raw);
      if(step===0){
        assert.equal(path,"next");
        assert.deepEqual(Object.keys(req).sort(),["position","unclaimed_nonce"]);
        assert.deepEqual(req.position,{direction:"first"});
      }else{
        assert.equal(step,1);
        assert.equal(path,"status");
        assert.deepEqual(req,expected);
      }
      const res=await phonePost((paid?"streams/":"grants/")+path,req);
      if(step++===0)assert.equal(res.entries[0].ticket,expected.ticket);
      else assert.deepEqual(res,{ticket:expected.ticket,state:"withdrawn"});
      child.stdin.write(JSON.stringify(res)+"\n");
    }
    assert.equal((await done)[0],0);
    assert(verified&&step===2);
    console.log(paid?"Verified Native Shell paid receipt recovery and withdrawal with local D1.":"Verified Native Shell recovery and confirmed withdrawal with local D1.");
  } finally {
    lines.close();
    child.stdin.end();
    if(child.exitCode===null)child.kill();
    await done;
  }
}
async function run(scenario,windowRead=false){
  const provider=scenario.startsWith("provider-")?scenario.slice(9):"openai";
  const gemini=provider==="gemini",anthropic=provider==="anthropic",eleven=provider==="elevenlabs";
  const upstream={
    openai:"https://api.openai.com/v1/models",anthropic:"https://api.anthropic.com/v1/models",
    deepseek:"https://api.deepseek.com/v1/models",xai:"https://api.x.ai/v1/models",
    gemini:"https://generativelanguage.googleapis.com/v1beta/models",fish:"https://api.fish.audio/model",ark:"https://ark.cn-beijing.volces.com/api/v3/models",elevenlabs:"https://api.elevenlabs.io/v1/models",openrouter:"https://openrouter.ai/api/v1/models"
  }[provider];
  const slot="DEVKEY_"+provider.toUpperCase()+"_TEST_SLOT_1";
  const target={gateway:"catalog.example.org",environment:"demo",provider,issuer:issuer.publicKey.export({format:"jwk"}).x};
  const audience="https://"+target.gateway+"/"+provider+(provider==="fish"?"/model":gemini?"/v1beta/models":provider==="ark"?"/api/v3/models":"/v1/models");
  const resource=hash(["devkey.cloud.catalog.test.v1",site,audience,target.environment,target.issuer].join("\0"));
  const timed=scenario==="window",mobile=scenario==="phone-invite", inviting=timed||mobile||scenario==="invite";
  const dual=scenario==="dual",team=scenario==="team";
  let roster;
  const clients=scenario==="clients";
  let windowTest,observedAt;
  const recovering=scenario.startsWith("recover-");
  const oauth=scenario==="recover-mcp-oauth"||scenario==="recover-mcp-http";
  const wag=oauth||scenario==="recover-mcp-wag"?require("./workload.cjs")({site,owner,resource,b64,hash,cli,oauth}):null;
  const withdraw=scenario==="withdraw";
  const approve=!withdraw&&scenario!=="deny"&&scenario!=="recover-deny"&&scenario!=="recover-mcp-denied";
  const inFlight=scenario==="in-flight";
  let invitation;const registration=[];
  const shared={ACCOUNT_SITE:site,GATEWAY_HOST:target.gateway,ENVIRONMENT:target.environment,
    PROVIDER:target.provider,POOL_ISSUER_ED25519:target.issuer};
  const doc=b64(JSON.stringify({v:1,at:Date.now()-100,pools:{demo:{provider,origin:"test",
    members:[{id:"only",kind:"plan",secret:slot}]}}}));
  const envelope=JSON.stringify({doc,sig:b64(sign(null,Buffer.from("shipkey-pools:v1."+doc),signer.privateKey))});
  const account=worker(accounts,{AUDIENCE:site,REGISTRATION:"open",GRANT_STATE:"catalog-test",GRANT_GATEWAY:target.gateway,
    ...wag?.bindings,
    ...(team||dual?{GRANT_STATE:dual?"catalog-team-dual-test":"catalog-team-test",GRANT_TEAM:resource}:{}),
    ...(recovering?{GRANT_WATCH:"catalog-test"}:{}),
    ...(clients?{GRANT_CLIENT_MANAGERS:owner,REVIEW_CLIENT_MANAGERS:owner,
      REVIEW_STATE:"paid-once-scoped",REVIEW_GATEWAY:target.gateway,REVIEW_ENVIRONMENT:target.environment,
      REVIEW_PROVIDER:provider,REVIEW_MODEL:"example-text",REVIEW_PUBLIC_KEY:signer.publicKey.export({format:"jwk"}).x}:{}),
    ...(inviting?{GRANT_ENROLLMENT:"invite-test"}:{}),
    ...(timed||mobile?{GRANT_INVITERS:owner}:{}),
    ...(timed?{GRANT_WINDOWS:owner,GRANT_WINDOW_STATUS:"catalog-test"}:{}),
    GRANT_ENVIRONMENT:target.environment,GRANT_PROVIDER:target.provider,GRANT_PUBLIC_KEY:target.issuer,
    GRANT_SEED:issuer.privateKey.export({format:"jwk"}).d},
    {name:"account",routes:["accounts.example.org/*"],d1Databases:{DB:"accounts-test"},ratelimits:{AUTH_LIMIT:limit("10101"),GRANT_LIMIT:limit("10102"),REVIEW_LIMIT:limit("10105")},
      outboundService:()=>{throw Error("unexpected network call")}});
  let calls=0,code,enrollment,originalPin,gid,lookupLink,failed=false,deniedAfterRevocation=false;
  const gateway=worker(edge,{...shared,CATALOG_STATE:live?"account-pool":"pool-catalog",
    POOL_SIGNER_ED25519:signer.publicKey.export({format:"jwk"}).x,
    POOL_ALLOW_PAID:"false",POOL_ORIGIN:"test",[slot]:"only_synthetic_secret",
    POOL_DOCUMENT_SHA256:createHash("sha256").update(envelope).digest("hex")},
    {name:"gateway",routes:["catalog.example.org/*"],kvNamespaces:live?["POOL_STORE"]:["REVOCATIONS","POOL_STORE"],
      serviceBindings:live?{GRANT_STATUS:"status"}:{},ratelimits:{INGRESS_LIMIT:limit("10103"),CATALOG_LIMIT:limit("10104")},
      outboundService:async req=>{
        assert.equal(req.url,upstream);
        const secret="only_synthetic_secret";
        assert.equal(req.headers.get("authorization"),gemini||anthropic||eleven?null:"Bearer "+secret);
        assert.equal(req.headers.get("x-api-key"),anthropic?secret:null);
        assert.equal(req.headers.get("x-goog-api-key"),gemini?secret:null);
        assert.equal(req.headers.get("xi-api-key"),eleven?secret:null);
        calls++;
        if(inFlight)assert.equal((await phonePost("logout",{})).signed_out,true);
        const id=provider==="openrouter"?"org/sample-v1:free":"sample-v1";
        const page=provider==="fish"?{items:[
          {_id:id,visibility:"public",samples:[{audio:secret}],author:{_id:secret}},
          {_id:"hidden",visibility:"private"},{_id:"shared",visibility:"unlist"}
        ]}:eleven?[{model_id:id,description:secret}]:gemini?{models:[{name:"models/"+id}],nextPageToken:secret}:{data:[{id,extra:secret}]};
        if(scenario==="recover-mcp-read"||wag){
          page.data=Array.from({length:55},(_,i)=>({id:"sample-v"+(100+i),extra:secret}));
        }
        return new Response(JSON.stringify(page),{headers:{"content-type":"application/json"}});
      }});
  const workers=[account,gateway];
  if(live)workers.push(worker(edge,{...shared,CATALOG_STATE:"grant-status"},
    {name:"status",d1Databases:{ACCOUNT_DB:"accounts-test"},outboundService:()=>{throw Error("unexpected status egress")}}));
  const runtime=new Miniflare(convertV4MiniflareOptions({workers,host:"127.0.0.1",cf:false}));
  const raw=live?Buffer.alloc(32,2):randomBytes(32),secret=b64(raw),timestamp=Math.floor(Date.now()/1000);
  const session_hash=hash("devkey.session.secret.v1\0",site,"\0",raw);
  const session_id=b64(Buffer.from(hash("devkey.session.label.v1\0",site,"\0",Buffer.from(session_hash,"base64url")),"base64url").subarray(0,16));
  const phonePost=async(path,value,login=false,session=secret)=>{
    const headers={"content-type":"application/json","cf-connecting-ip":"192.0.2.17"};
    if(!login)headers.authorization="Bearer "+session;
    const response=await runtime.dispatchFetch(site+"/v1/"+path,{method:"POST",headers,body:JSON.stringify(value)});
    assert.equal(response.status,200,path);return response.json();
  };
  async function otherSession(otherUser){
    const pair=otherUser?generateKeyPairSync("ec",{namedCurve:"prime256v1"}):phone;
    const public_key=pair.publicKey.export({format:"der",type:"spki"}).subarray(-65).toString("base64");
    const raw=randomBytes(32), session_hash=hash("devkey.session.secret.v1\0",site,"\0",raw);
    const timestamp=Math.floor(Date.now()/1000);
    const message=["devkey.session.v1",site,otherUser?"enroll":"login",public_key,session_hash,timestamp].join("\n");
    const proof=sign("sha256",Buffer.from(message),pair.privateKey).toString("base64");
    const created=await phonePost("session",{public_key,session_hash,timestamp,enroll:otherUser,signature:proof},true);
    assert.equal(created.account_id===owner,!otherUser);
    return b64(raw);
  }
  let db;
  const sequence=[];
  function deviceSql(operation,...args){
    return execFileSync(cli,[operation,site,owner,enrollment.device,...args],{encoding:"utf8",
      input:JSON.stringify(enrollment),timeout:5000}).trim();
  }
  // Finish each Worker response before the next request or any phone
  // interaction. Never keep an undrained workerd stream across a poll.
  async function receive(url,init) {
    const response=await runtime.dispatchFetch(url,init);
    return {status:response.status,type:response.headers.get("content-type"),
      body:Buffer.from(await response.arrayBuffer())};
  }
  const server=createServer(async(req,res)=>{
    try{
      const url="https://"+req.url.slice(1);
      const headers={"cf-connecting-ip":"192.0.2.18"};
      let reply;
      if(url==="https://"+target.gateway+"/healthz"){
        assert.equal(req.method,"GET");
        assert(!req.headers.authorization&&!req.headers.cookie&&!req.headers["x-api-key"]);
        assert.equal(sequence.length,0);
        if(invitation)assert.deepEqual(registration,["join","check"]);
        sequence.push("health");
        reply=await receive(url,{headers});
        assert.deepEqual(JSON.parse(reply.body),{service:"devkey-gateway",version:1});
        assert.equal(calls,0);
      }else if(oauth&&url===site+"/oauth/token"){
        assert(req.method==="POST"&&!req.headers.authorization&&req.headers["content-type"]==="application/x-www-form-urlencoded");
        const chunks=[];for await(const chunk of req)chunks.push(chunk);
        enrollment=wag.enrollment;
        assert.equal((await db.prepare(deviceSql("enroll")).first()).device,enrollment.device);
        reply=await wag.exchange(receive,db,Buffer.concat(chunks));
      }else if(url===site+"/v1/grants/enroll"&&invitation){
        assert.equal(req.method,"POST");
        assert.equal(req.headers["content-type"],"application/json");assert(!req.headers.authorization);
        const chunks=[];for await(const chunk of req)chunks.push(chunk);
        const body=Buffer.concat(chunks);
        assert(!body.includes(invitation.seed)&&!body.includes("dk1."));
        const proof=JSON.parse(body);
        registration.push(proof.action);
        reply=await receive(url,{method:"POST",headers:{...headers,"content-type":"application/json"},body});
        assert(!reply.body.includes(invitation.seed));
        const row=await db.prepare(invitation.check).first();
        assert.equal(row.device,proof.device);assert.equal(row.state,"used");
        if(registration.length===3){
          assert(!timed&&deniedAfterRevocation);
          assert.equal(proof.action,"check");
          assert.equal(reply.status,403);
        }else{
          assert.equal(reply.status,200);
          assert.equal((await db.prepare("SELECT COUNT(*) AS n FROM catalog_grants").first()).n,0);
          if(timed&&proof.action==="check")await windowTest.open(proof.device);
        }
      }else if(timed&&url===site+"/v1/grants/window-status"){
        assert.equal(req.method,"POST");
        assert(!req.headers.authorization&&!req.headers.cookie);
        const chunks=[];for await(const chunk of req)chunks.push(chunk);
        const query=JSON.parse(Buffer.concat(chunks));
        const prior=calls;
        reply=await windowTest.inspect(query);
        if(windowRead&&observedAt===undefined)observedAt=JSON.parse(reply.body).at;
        assert.equal(calls,prior);
        sequence.push("status");
      }else if(url===audience){
        assert.equal(req.method,"GET");assert(req.headers.authorization?.startsWith("Bearer sk1."));
        sequence.push("read");
        const read=()=>receive(url,{headers:{...headers,authorization:req.headers.authorization}});
        if(scenario==="sessions"){
          // Another user's global sign-out and an unrelated session ending
          // must not retire this owner's approving session.
          assert.equal((await phonePost("logout-all",{},false,await otherSession(true))).signed_out,true);
          assert.equal((await phonePost("logout",{},false,await otherSession(false))).signed_out,true);
        }
        reply=await read();
        assert.equal(reply.status,inFlight?403:200);
        if(live&&(!repeat||calls===2)){
          if(recovering||scenario==="logout"||scenario.startsWith("provider-"))assert.equal((await phonePost("logout",{})).signed_out,true);
          if(scenario==="sessions"){
            const other=await otherSession(false);
            await phonePost("revoke-session",{session_id},false,other);
            assert.equal((await db.prepare("SELECT revoked FROM sessions WHERE session_hash=?").bind(session_hash).first()).revoked,1);
            assert.equal((await phonePost("logout",{},false,other)).signed_out,true);
          }
          if(team)await roster.retire(enrollment.device);
          if(scenario==="ticket"){
            const sql=deviceSql("retire",gid);
            const row=await db.prepare(sql).first();
            assert.equal(row.grant_id,gid);
            assert.equal(await db.prepare(sql).first(),null);
            assert.equal((await db.prepare("SELECT revoked FROM devices WHERE owner=?").bind(owner).first()).revoked,0);
            assert.equal((await db.prepare("SELECT revoked FROM sessions WHERE session_hash=?").bind(session_hash).first()).revoked,0);
          }
          if(timed){
            await windowTest.stop();
          }else if(mobile){
            await invitation.withdraw(enrollment.device,originalPin);
          }else if(scenario==="device"||invitation){
            const row=await db.prepare(deviceSql("revoke")).first();
            assert.equal(row.device,enrollment.device);
          }
          if(scenario==="account")await db.prepare("UPDATE accounts SET disabled=1 WHERE id=?").bind(owner).run();
          const retired=await read();
          const record=await db.prepare("SELECT unixepoch() AS current").first();
          const claims=JSON.parse(Buffer.from(req.headers.authorization.split(".")[1],"base64url"));
          assert.deepEqual(claims.p,[provider]);assert.equal(claims.aud,audience);
          assert(record.current<claims.exp,"token expired before the revocation check");
          assert.equal(retired.status,403);
          assert(!/sample-v1|sk1[.]|synthetic/.test(retired.body.toString("utf8")));
          deniedAfterRevocation=true;
        }
      }else{
        assert.equal(req.method,"POST");
        assert.equal(req.headers["content-type"],"application/json");
        if(!oauth||url!==site+"/v1/grants/request")assert(!req.headers.authorization);
        const submit=timed?"window-request":"request";
        const path=url===site+"/v1/grants/"+submit?submit:recovering&&url===site+"/v1/grants/watch"?"watch":"collect";
        assert.equal(url,site+"/v1/grants/"+path);sequence.push(path);
        const bytes=[];for await(const chunk of req)bytes.push(chunk);
        const body=Buffer.concat(bytes);
        assert.equal(Number(req.headers["content-length"]),body.length);
        if(path===submit){
          const {claim,public_key}=JSON.parse(body);
          assert.equal(claim.owner,owner);
          enrollment={site,owner,device:claim.device,public_key};
          gid="cg-"+claim.ticket;
          if(invitation){
            assert.deepEqual(registration,["join","check"]);
            assert.equal((await db.prepare(invitation.check).first()).device,claim.device);
          }else if(oauth){
            assert.deepEqual(enrollment,wag.enrollment);
          }else if(live){
            const row=await db.prepare(deviceSql("enroll")).first();
            assert.equal(row.device,enrollment.device);
            if(team)await roster.assign(enrollment.device);
          }else await db.prepare("INSERT INTO devices(owner,device,public_key) VALUES(?,?,?)").bind(owner,claim.device,public_key).run();
        }
        if(wag&&path==="collect")await wag.beforeCollect(receive,db,body);
        if(wag&&!oauth&&path===submit)await wag.check(receive,db,JSON.parse(body));
        if(oauth&&path===submit)reply=await wag.submit(receive,db,body,req.headers.authorization);
        else if(timed&&path===submit){
          if(windowRead)assert.equal(JSON.parse(body).claim.issued,observedAt);
          ({reply,code}=await windowTest.issue(JSON.parse(body)));
        }else reply=await receive(url,{method:"POST",headers:{...headers,"content-type":"application/json"},body});
        if(path==="watch"){
          const query=JSON.parse(body);
          assert.deepEqual(Object.keys(query).sort(),["claim","nonce","public_key","signature","timestamp"]);
          assert.equal("cg-"+query.claim.ticket,gid);
          const state=sequence.length===3?"pending":approve?"approved":"denied";
          assert.deepEqual(JSON.parse(reply.body),{ticket:query.claim.ticket,nonce:query.nonce,state});
          assert.equal(calls,0);
          if(scenario==="recover-mcp-withdraw"&&state==="approved"){
            const {ticket,device,issued}=query.claim;
            const result=await phonePost("grants/status",{ticket,device,issued,withdraw:true});
            assert.equal(result.state,"withdrawn");
          }
        }
        if(!timed&&(path==="collect"||path==="watch")&&sequence.length===3){
          const claim=await phonePost("grants/next",live?{ticket:gid.slice(3)}:{});
          assert.equal("cg-"+claim.ticket,gid);
          assert.deepEqual(claim.target,target);
          const message=["devkey.cloud.catalog.request.v1",site,owner,claim.device,claim.ticket,claim.issued,resource].join("\n");
          const short=hash("devkey.cloud.check.v1\0",message);
          code=short.slice(0,6)+"-"+short.slice(6,12);
          let decision;
          if(live){
            // Use the enrolled client and original route, not the returned inbox fields.
            const pin=execFileSync(cli,["cloud-pin",owner,enrollment.device],{
              input:JSON.stringify({site,target}),encoding:"utf8",timeout:4000
            }).trim();
            assert.equal(pin,"dc1-"+hash(["devkey.cloud.client.v1",resource,owner,enrollment.device,""].join("\0")));
            if(mobile)originalPin=pin;
            const useLink=["recover-normal","recover-deny","recover-mcp-http",
              "recover-mcp-read","recover-mcp-denied"].includes(scenario);
            if(useLink)assert(lookupLink);
            const result=spawnSync(ui,["account::grants::tests::catalog_worker_decision","--exact","--ignored","--nocapture"],
              {encoding:"utf8",timeout:15000,env:{...process.env,DEVKEY_TEST_CATALOG_INBOX:JSON.stringify(claim),
                ...(useLink?{DEVKEY_TEST_CATALOG_LINK:lookupLink}:{}),
                DEVKEY_TEST_CATALOG_PIN:pin,DEVKEY_TEST_CATALOG_DECISION:approve||withdraw?"approve":"deny"}});
            assert.equal(result.status,0,"phone fixture failed");
            decision=JSON.parse(result.stdout.match(/TEST_CATALOG_DECISION=(.+)/)[1]);
            assert.deepEqual(decision.claim,claim);
            assert.equal(decision.session_id,session_id);
            assert.equal(decision.approve,approve||withdraw);
          }else{
            const proof=signature(["devkey.cloud.catalog.decision.v1","approve",session_id,message].join("\n"));
            decision={claim,approve:true,signature:proof,session_id};
          }
          const ack=await phonePost("grants/decide",decision);
          assert.equal(ack.state,approve||withdraw?"approved":"denied");
          if(withdraw){
            const {ticket,device,issued}=claim;
            const check={ticket,device,issued,withdraw:false};
            assert.deepEqual(await phonePost("grants/status",check),{ticket,state:"approved"});
            const pressed=spawnSync(ui,["account::grants::tests::withdrawal_with_worker","--exact","--ignored","--nocapture"],
              {encoding:"utf8",timeout:15000,env:{...process.env,DEVKEY_TEST_CATALOG_INBOX:JSON.stringify(claim)}});
            assert.equal(pressed.status,0,"phone withdrawal fixture failed");
            const q=JSON.parse(pressed.stdout.match(/TEST_WITHDRAW=(.+)/)[1]);
            assert.deepEqual(q,{...check,withdraw:true});
            await recoverReceipt(q,phonePost);
            assert.deepEqual(await phonePost("grants/status",check),{ticket,state:"denied"});
          }
        }
      }
      // Discard the actual Worker reply after it committed. A second pickup
      // after a lost token must be rejected by the account Worker.
      if(scenario==="recover-token"&&sequence.length===5){
        assert.equal(reply.status,403);
        res.writeHead(403);res.end("denied");return;
      }
      const revokedCheck=url===site+"/v1/grants/enroll"&&registration.length===3;
      assert.equal(reply.status,revokedCheck||(inFlight&&url===audience)?403:200);
      if(reply.status===403)assert.equal(reply.body.toString("utf8"),revokedCheck?"Account or session unavailable":"denied");
      else assert.equal(reply.type?.split(";")[0],"application/json");
      assert(reply.body.length>0);
      if(recovering&&({"recover-mcp-lost":5,"recover-mcp-drop":6,"recover-ack":2,"recover-pending":3,"recover-token":4,"recover-read":5})[scenario]===sequence.length){
        res.writeHead(503);res.end("simulated reply loss");return;
      }
      res.writeHead(reply.status,{"content-type":reply.type||"text/plain","cache-control":"no-store","content-length":reply.body.length});
      res.end(reply.body);
    }catch(e){
      failed=true;
      if(wag)console.error("WAG fixture",e.stack?.match(/(?:workload|oauth)[.]cjs:(\d+)/)?.[1]||"",typeof e.actual==="number"?e.actual:"");
      if(timed)console.error("window fixture",e.stack?.match(/window[.]cjs:(\d+)/)?.[1]||"",typeof e.actual==="number"?e.actual:"");
      console.error("isolated bridge failed",scenario,sequence.join(","),e.code||e.name,e.cause?.code||"",e.stack?.match(/check[.]cjs:(\d+)/)?.[1]||"");
      if(res.headersSent)res.destroy();
      else {res.writeHead(500);res.end()}
    }
  });
  try{
    db=await runtime.getD1Database("DB","account");
    for(const name of readdirSync(resolve(accounts,"migrations")).sort()){
      const sql=readFileSync(resolve(accounts,"migrations",name),"utf8").replace(/^--.*$/gm,"");
      for(const statement of sql.trim().split(/\n(?=CREATE )/))await db.prepare(statement).run();
    }
    if(wag)await wag.install(db);
    if(live)await db.prepare(readFileSync(resolve(edge,"account-ticket.sql"),"utf8")).run();
    if(inviting){
      await db.prepare("INSERT INTO accounts(id,public_key,created) VALUES(?,?,unixepoch())").bind(owner,pub).run();
      invitation=await require("./enrollment.cjs")({cli,db,receive,profile:{site,owner,target},resource,b64,hash});
    }else if(scenario==="device"){
      const disabled=await receive(site+"/v1/grants/enroll",{method:"POST",body:"{}"});
      assert.equal(disabled.status,404);
    }
    const login=signature(["devkey.session.v1",site,"enroll",pub,session_hash,timestamp].join("\n"));
    const user=await phonePost("session",{timestamp,session_hash,enroll:true,public_key:pub,signature:login},true);
    assert.equal(user.account_id,owner);
    if(team)roster=await require("./team.cjs")({cli,db,site,target,owner,resource,receive,secret,b64,hash});
    if(clients)return await require("./phone-clients.cjs")({
      textResource:hash(["devkey.cloud.catalog.test.v1",site,audience,target.environment,signer.publicKey.export({format:"jwk"}).x].join("\0")),
      ui,db,site,owner,resource,otherSession,receive,secret,session_id,b64,hash,signature
    });
    if(mobile){
      const closed=await receive(site+"/v1/grants/clients",{method:"POST",
        body:JSON.stringify({client_action:"list",after:"",nonce:b64(randomBytes(32))}),
        headers:{authorization:"Bearer "+secret,"content-type":"application/json","cf-connecting-ip":"192.0.2.17"}});
      assert.equal(closed.status,404);
    }
    if(timed) windowTest=await require("./window.cjs")({cli,ui,db,site,owner,target,resource,invitation,otherSession,receive,secret,session_id,b64,hash});
    else if(mobile) invitation=await require("./phone-invite.cjs")({
      ui,db,site,owner,target,resource,invitation,otherSession,receive,secret,session_id,b64,hash
    });
    else if(inviting||scenario==="device"){
      assert.equal((await receive(site+"/v1/grants/window-status",{method:"POST",body:"{}"})).status,404);
      assert.equal((await receive(site+"/v1/grants/window-request",{method:"POST",body:"{}"})).status,404);
      const disabled=await receive(site+"/v1/grants/invite",{method:"POST",body:"{}",
        headers:{authorization:"Bearer "+secret,"content-type":"application/json","cf-connecting-ip":"192.0.2.17"}});
      assert.equal(disabled.status,404);
    }
    await (await runtime.getKVNamespace("POOL_STORE","gateway")).put("pools",envelope);
    if(!live)await (await runtime.getKVNamespace("REVOCATIONS","gateway")).put("revoked",JSON.stringify({at:Date.now()-50,revoked:[]}));
    if(dual)return await require("./cosign.cjs")({cli,ui,db,site,target,owner,resource,receive,secret,session_id,b64,hash,signature,phonePost,audience,calls:()=>calls});
    server.listen(0,"127.0.0.1");await once(server,"listening");
    if(recovering){
      await require("./recovery.cjs")({scenario,server,cli,wag,profile:{site,owner,target},compile,sequence,codex:mode==="--codex-link",
        onLink:url=>{lookupLink=url;},state:()=>({code,gid,calls,failed,deniedAfterRevocation})});
      const row=await db.prepare("SELECT state FROM catalog_grants WHERE owner=?").bind(owner).first();
      const expected=({"recover-mcp-http":"approved","recover-mcp-withdraw":"denied","recover-mcp-swap":"approved"})[scenario];
      assert.equal(row.state,expected||(approve?"collected":"denied"));
      if(["recover-mcp-http","recover-mcp-read","recover-mcp-denied"].includes(scenario))
        console.log("Verified session-bound catalog link through phone decision: "+scenario);
      console.log("Verified isolated catalog recovery: "+scenario);
      return;
    }
    const child=spawn("cargo",["test","--manifest-path",resolve(__dirname,"Cargo.toml"),"--offline","--locked",
      "grant_client_with_packaged_workers","--","--ignored","--nocapture"],{
      env:{...process.env,DEVKEY_GRANT_TEST_CASE:team?"ticket":mobile?"invite":scenario,DEVKEY_WINDOW_MCP:windowRead?"yes":"no",DEVKEY_WINDOW_REPEAT:repeat?"yes":"no",DEVKEY_GRANT_TEST_ENDPOINT:"127.0.0.1:"+server.address().port,
        DEVKEY_GRANT_TEST_PROFILE:JSON.stringify({site,owner,target})},timeout:repeat?310000:100000});
    if(invitation)child.stdin.end(invitation.code);
    let output="";
    for(const stream of [child.stdout,child.stderr])stream.on("data",chunk=>output+=chunk);
    const [exitCode]=await once(child,"close");
    assert.equal(exitCode,0,"Rust transport test failed after "+sequence.join(","));
    if(timed){
      const query=["health","status"];
      if(!windowRead)query.push("status","status","status","status");
      const spend=["window-request","collect","read","status"];
      assert.deepEqual(sequence,[...query,...spend,...(repeat?["status",...spend]:[])]);
    }else assert.deepEqual(sequence,approve?["health","request","collect","collect","read"]:["health","request","collect","collect"]);
    assert.equal(failed,false);
    assert.equal(deniedAfterRevocation,live&&approve);
    assert.equal(calls,repeat?2:Number(approve));
    const row=await db.prepare("SELECT state FROM catalog_grants WHERE owner=?").bind(owner).first();
    assert.equal(row.state,approve&&!timed&&scenario!=="ticket"?"collected":"denied");
    if(windowRead){
      const message="Verified one MCP window read, another connection refused and no replay.";
      assert(output.includes(message)&&output.includes("Verified read-only environment snapshot: inactive (0)"));
      assert(!output.includes("sk1.")&&!output.includes("only_synthetic_secret")&&!output.includes(secret));
      assert(!output.includes(invitation.seed)&&!output.includes("dk1."));
      console.log(message);
      return;
    }
    if(timed){
      assert(output.includes("Verified signed MCP enrollment check before offering a grant, without submitting."));
      const marker="Verified four HTTP window checks across sessions without spending or refreshing the budget.";
      assert(output.includes(marker));
      console.log(marker);
      console.log("Verified signed MCP device check with both packaged Workers.");
      for(const mark of ["available (2)","inactive (0)",...(repeat?["cooldown (1)","available (1)"]:[])])
        assert(output.includes("Verified read-only environment snapshot: "+mark));
      console.log("Verified pinned MCP window status, cooldown and stop without spending.");
    }
    assert(output.includes("Verified Rust client through both packaged Workers."));
    assert(output.includes("核对码 "+code));
    assert(!output.includes("sk1.")&&!output.includes("only_synthetic_secret")&&!output.includes(secret));
    if(invitation)assert(!output.includes(invitation.seed)&&!output.includes("dk1."));
    if(invitation&&!timed){
      assert.deepEqual(registration,["join","check","check"]);
      assert(output.includes("Verified pinned probe before and after device revocation."));
      console.log("Verified pinned client before and after revocation: "+scenario);
    }
    if(team)console.log("Verified scoped team removal before approval, before collection and at live gateway use.");
    if(live) console.log("Verified Native Shell and Rust live grant case: "+scenario);
    else console.log("Verified Rust client, matching phone code, pending poll, signed decision and exactly one isolated gateway read.");
  }finally{server.close();await runtime.dispose()}
}
if(repeat||mode==="--window"){
  run("window").then(()=>repeat?undefined:run("window",true)).catch(e=>{console.error(e);process.exitCode=1});
}else if(mode==="--cosign"){
  run("dual").catch(e=>{console.error(e);process.exitCode=1});
}else if(mode==="--enrollment"){
  run("team").then(()=>run("clients")).then(()=>run("invite")).then(()=>run("phone-invite")).catch(e=>{console.error(e);process.exitCode=1});
}else if(mode==="--reviewed"){
  require("./reviewed.cjs")({recoverReceipt,accounts,edge,worker,issuer,limit,owner,site,b64,hash,pub,signature,ui,cli,compile})
    .catch(e=>{console.error(e);process.exitCode=1});
}else if(mode==="--codex-link"){
  run("recover-mcp-http").then(()=>console.log("Verified private catalog link from Codex through a signed phone decision."))
    .catch(e=>{console.error(e);process.exitCode=1});
}else if(mode==="--recovery"){
  (async()=>{for(const name of ["mcp-http","mcp-oauth","mcp-wag","normal","ack","pending","token","read","deny","mcp-read","mcp-denied","mcp-withdraw","mcp-lost","mcp-drop","mcp-swap"])await run("recover-"+name)})()
    .catch(e=>{console.error(e);process.exitCode=1});
}else (async()=>{for(const scenario of live?["withdraw","in-flight","ticket","sessions","deny","logout","device","account",
    "provider-anthropic","provider-xai","provider-deepseek","provider-openrouter","provider-gemini","provider-elevenlabs","provider-ark","provider-fish"]:["snapshot"])await run(scenario)})().catch(e=>{console.error(e);process.exitCode=1});
