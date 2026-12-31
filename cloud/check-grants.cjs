// Node 24. Exercise the compiled account Worker with ephemeral P-256,
// a real local D1 and optional read-only Rust gateway. All networking is local.
const {createHash,generateKeyPairSync,randomBytes,sign,verify}=require("node:crypto");
const {readFileSync,readdirSync}=require("node:fs");
const {resolve}=require("node:path");
const {Miniflare,Response,convertV4MiniflareOptions}=require("miniflare");
const assert=require("node:assert/strict");
const b64=x=>Buffer.from(x).toString("base64url");
const hash=(...parts)=>b64(createHash("sha256").update(parts.join("\0")).digest());
const now=()=>Math.floor(Date.now()/1000);
const issuer=generateKeyPairSync("ed25519"),poolKey=generateKeyPairSync("ed25519");
const issuerPublic=issuer.publicKey.export({format:"jwk"}).x;
const site="https://accounts.example.com",gateway="registry.example.com";
const target={gateway,environment:"demo",provider:"openai",issuer:issuerPublic};
const aud="https://"+gateway+"/openai/v1/models";
const resource=hash("devkey.cloud.catalog.test.v1",site,aud,"demo",issuerPublic);
const options=(root,bindings,extra)=>convertV4MiniflareOptions({
  modules:[{type:"ESModule",path:resolve(root,"build/index.js")},{type:"CompiledWasm",path:resolve(root,"build/index_bg.wasm")}],
  modulesRoot:resolve(root,"build"),compatibilityDate:"2026-03-01",host:"127.0.0.1",cf:false,bindings,...extra
});
const limit=namespace_id=>({namespace_id,simple:{limit:60,period:60}});
function user(){
  const k=generateKeyPairSync("ec",{namedCurve:"prime256v1"});
  const raw=k.publicKey.export({format:"der",type:"spki"}).subarray(-65);
  const pub=raw.toString("base64");
  const id=b64(createHash("sha256").update("devkey.account.v1\0"+site+"\0").update(raw).digest());
  const device=hash("devkey.cloud.client.v1",site,pub);
  return {pub,id,device,sign:text=>sign("sha256",Buffer.from(text),k.privateKey).toString("base64")};
}
function session(u){
  const raw=randomBytes(32),secret=b64(raw),timestamp=now();
  const session_hash=b64(createHash("sha256").update("devkey.session.secret.v1\0"+site+"\0").update(raw).digest());
  const label=b64(createHash("sha256").update("devkey.session.label.v1\0"+site+"\0").update(Buffer.from(session_hash,"base64url")).digest().subarray(0,16));
  const msg=["devkey.session.v1",site,"enroll",u.pub,session_hash,timestamp].join("\n");
  return {secret,label,proof:{public_key:u.pub,enroll:true,session_hash,timestamp,signature:u.sign(msg)}};
}
function request(owner,client){
  const secret=b64(randomBytes(32)),ticket=hash("devkey.cloud.pickup.v1",site,secret),issued=now()-1;
  const claim={owner:owner.id,device:client.device,ticket,issued,target};
  const message=["devkey.cloud.catalog.request.v1",site,owner.id,client.device,ticket,issued,resource].join("\n");
  const proof={claim,public_key:client.pub,signature:client.sign(message)};
  function decide(user,session,approve=true){
    const text=["devkey.cloud.catalog.decision.v1",approve?"approve":"deny",session.label,message].join("\n");
    return {claim,session_id:session.label,approve,signature:user.sign(text)};
  }
  function watch(timestamp=now(),nonce=b64(randomBytes(32))){
    const text=["devkey.cloud.catalog.watch.v1",timestamp,nonce,message].join("\n");
    return {claim,public_key:client.pub,timestamp,nonce,signature:client.sign(text)};
  }
  return {claim,proof,pickup:{claim,secret},decide,watch};
}
async function read(token,ticket,root){
  const doc=b64(JSON.stringify({v:1,at:Date.now()-1000,pools:{lab:{provider:"openai",origin:"test",
    members:[{id:"example",kind:"plan",secret:"DEVKEY_OPENAI_TEST_SLOT_1"}]}}}));
  const raw=JSON.stringify({doc,sig:b64(sign(null,Buffer.from("shipkey-pools:v1."+doc),poolKey.privateKey))});
  const calls=[];
  const edge=new Miniflare(options(root,{CATALOG_STATE:"pool-catalog",GATEWAY_HOST:gateway,ENVIRONMENT:"demo",PROVIDER:"openai",
    POOL_ORIGIN:"test",POOL_ALLOW_PAID:"false",POOL_ISSUER_ED25519:issuerPublic,POOL_SIGNER_ED25519:poolKey.publicKey.export({format:"jwk"}).x,
    POOL_DOCUMENT_SHA256:createHash("sha256").update(raw).digest("hex"),DEVKEY_OPENAI_TEST_SLOT_1:"synthetic_service_credential"},
    {kvNamespaces:["POOL_STORE","REVOCATIONS"],ratelimits:{INGRESS_LIMIT:limit("11121"),CATALOG_LIMIT:limit("11122")},
      outboundService:async req=>{calls.push(req);return new Response('{"data":[{"id":"example"}]}',{headers:{"content-type":"application/json"}})}}));
  try{
    await (await edge.getKVNamespace("POOL_STORE")).put("pools",raw);
    const rev=await edge.getKVNamespace("REVOCATIONS");
    const fetch=()=>edge.dispatchFetch(aud,{headers:{authorization:"Bearer "+token,"cf-connecting-ip":"192.0.2.1"}});
    await rev.put("revoked",JSON.stringify({at:Date.now()-50,revoked:[]}));
    const res=await fetch();assert.equal(res.status,200);
    assert.deepEqual(await res.json(),{data:[{id:"example"}]});
    await rev.put("revoked",JSON.stringify({at:Date.now()-10,revoked:["cg-"+ticket]}));
    assert.equal((await fetch()).status,403);
    assert.equal(calls.length,1);
    assert.equal(calls[0].url,"https://api.openai.com/v1/models");
    assert.equal(calls[0].headers.get("authorization"),"Bearer synthetic_service_credential");
    console.log("Verified cloud sk1 issuance, one isolated model read and gateway revocation.");
  }finally{await edge.dispose()}
}
async function migrate(db,root){
  for(const name of readdirSync(resolve(root,"migrations")).sort()){
    const sql=readFileSync(resolve(root,"migrations",name),"utf8").replace(/^--.*$/gm,"");
    for(const statement of sql.trim().split(/\n(?=CREATE )/))await db.prepare(statement).run();
  }
}
async function checkReadiness(root,opts,policy){
  const local=new Miniflare(options(root,{AUDIENCE:site,REGISTRATION:policy},opts));
  try{
    const db=await local.getD1Database("DB");
    await migrate(db,root);
    const a=user(), b=user();
    const send=async(data,status=200,path="session")=>{
      const res=await local.dispatchFetch(site+"/v1/"+path,{method:"POST",
        headers:{"content-type":"application/json","cf-connecting-ip":"192.0.2.30"},body:JSON.stringify(data)});
      assert.equal(res.status,status);
      assert.equal(res.headers.get("cache-control"),"no-store");
      return status===200 ? res.json() : res.text();
    };
    function check(u,origin=site,timestamp=now()){
      const readiness_nonce=b64(randomBytes(16));
      const signature=u.sign(["devkey.registration.check.v1",origin,u.pub,readiness_nonce,timestamp].join("\n"));
      return {public_key:u.pub,readiness_nonce,timestamp,signature};
    }
    async function expect(u,state,extra={}){
      const q=check(u), r=await send(q);
      assert.ok(Math.abs(r.observed-now())<5);
      assert.deepEqual(r,{account_id:u.id,readiness_nonce:q.readiness_nonce,observed:r.observed,registration:{state,...extra}});
    }
    const initial=policy==="approved"?"missing":policy;
    await expect(a,initial);
    const q=check(a);
    await send(q,400,"register");
    await send({...q,enroll:true},400);
    await send({...q,public_key:b.pub},403);
    await send({...q,readiness_nonce:check(b).readiness_nonce},403);
    await send(check(a,"https://other.example.com"),403);
    await send(check(a,site,now()-95),403);
    const expires=now()+600;
    const approve=async(start,end)=>db.prepare("INSERT OR REPLACE INTO registration_approvals(account_id,approved_at,expires) VALUES(?,?,?)").bind(a.id,start,end).run();
    if(policy==="approved"){
      await approve(now()-600,now()-1);
      await expect(a,"expired");
      await approve(now()+120,expires);
      await expect(a,"future");
    }
    await approve(now()-1,expires);
    for(let i=0;i<2;i++){
      if(policy==="approved")await expect(a,"approved",{expires});
      else await expect(a,initial);
      await expect(b,initial);
    }
    const count=async table=>(await db.prepare("SELECT count(*) AS n FROM "+table).first()).n;
    assert.equal(await count("accounts"),0);
    assert.equal(await count("sessions"),0);
    assert.equal(await count("registration_approvals"),1);
    if(policy==="closed"){
      await send(session(a).proof,403);
    }else{
      assert.equal((await send(session(a).proof)).account_id,a.id);
      assert.equal(await count("registration_approvals"),0);
      await expect(a,"registered");
      await expect(b,initial);
      assert.equal(await count("sessions"),1);
      await db.prepare("UPDATE accounts SET disabled=1 WHERE id=?").bind(a.id).run();
      await expect(a,"disabled");
      await send(session(a).proof,403);
    }
    console.log("Verified read-only registration checks with policy "+policy+".");
  }finally{await local.dispose()}
}
async function checkHistory(root,bindings,opts){
  const paidKey=generateKeyPairSync("ed25519");
  const local=new Miniflare(options(root,{
    ...bindings,REVIEW_STATE:"paid-once",REVIEW_CLEANUP:"expired-only",
    REVIEW_GATEWAY:gateway,REVIEW_ENVIRONMENT:"demo",REVIEW_PROVIDER:"openai",
    REVIEW_MODEL:"demo-text",REVIEW_PUBLIC_KEY:paidKey.publicKey.export({format:"jwk"}).x,
    REVIEW_SEED:paidKey.privateKey.export({format:"jwk"}).d,REVIEW_STORE_KEY:b64(randomBytes(32))
  },{...opts,ratelimits:{...opts.ratelimits,REVIEW_LIMIT:limit("11113")}}));
  try{
    const db=await local.getD1Database("DB");
    await migrate(db,root);
    async function apply(path){
      const sql=readFileSync(resolve(__dirname,path),"utf8").replace(/^--.*$/gm,"");
      for(const statement of sql.trim().split(/\n(?=CREATE |DROP )/))await db.prepare(statement).run();
    }
    await apply("review-schema.sql");
    const alice=user(),bob=user(),client=user(),old=session(alice),fresh=session(alice),other=session(bob);
    async function send(path,data,s,expected=200){
      const headers={"content-type":"application/json","cf-connecting-ip":"192.0.2.120"};
      if(s)headers.authorization="Bearer "+s.secret;
      const res=await local.dispatchFetch(site+"/v1/"+path,{method:"POST",headers,body:JSON.stringify(data)});
      assert.equal(res.status,expected,path+" HTTP "+res.status+" expected "+expected);
      assert.equal(res.headers.get("cache-control"),"no-store");
      const text=await res.text();
      assert(text.length<=2048);
      for(const v of [old.secret,fresh.secret,other.secret,old.proof.session_hash,"HISTORY_CANARY"])assert(!text.includes(v));
      if(expected===200)return JSON.parse(text);
      assert(!text.includes("entries"));
    }
    for(const s of [old,fresh,other])await send("session",s.proof);
    await db.prepare("INSERT INTO devices(owner,device,public_key) VALUES(?,?,?)").bind(alice.id,client.device,client.pub).run();
    await db.prepare("INSERT INTO review_access VALUES(?,?,1)").bind(alice.id,client.device).run();
    for(const [queue,route,source] of [["catalog","grants","catalog_grants"],["paid","streams","review_requests"]]){
      const path=route+"/next",table="decision_"+queue;
      const query=before=>({history_nonce:b64(randomBytes(32)),before});
      async function page(user,s,before=0){
        const q=query(before),p=await send(path,q,s);
        assert.deepEqual({...p,entries:null},{...q,owner:user.id,session_id:s.label,observed:p.observed,queue,entries:null,more:p.more});
        assert(Math.abs(now()-p.observed)<=5);
        return p;
      }
      await send(path,query(0),fresh,404);
      await apply("history/"+queue+".sql");
      assert.deepEqual((await page(alice,fresh)).entries,[]);
      await send(path,query(0),null,403);
      for(const bad of [query(-1),query(2**53),{...query(0),owner:alice.id},{...query(0),ticket:b64(randomBytes(32))},{...query(0),history_nonce:"x"}]){
        await send(path,bad,other,403);
      }
      let ticket;
      if(queue==="catalog"){
        const r=request(alice,client);
        ticket=r.claim.ticket;
        await send("grants/request",r.proof);
        assert.deepEqual((await page(alice,fresh)).entries,[]);
        await send("grants/decide",r.decide(alice,old),old);
        await send("grants/decide",r.decide(alice,old),old,403);
        await send("grants/status",{ticket,device:client.device,issued:r.claim.issued,withdraw:true},old);
      }else{
        // Seed a synthetic state transition; no model, credential or network call.
        ticket=b64(randomBytes(32));
        await db.prepare("INSERT INTO review_requests(owner,device,ticket,resource,issued,expires,state,details) VALUES(?,?,?,?,unixepoch(),unixepoch()+180,'pending','HISTORY_CANARY')")
          .bind(alice.id,client.device,ticket,resource).run();
        await db.prepare("UPDATE review_requests SET state='approved',details=NULL,approval_session=?").bind(old.proof.session_hash).run();
        await db.prepare("UPDATE review_requests SET state='spent'").run();
      }
      const p=await page(alice,fresh);
      assert.equal(p.more,false);
      assert.deepEqual(p.entries,[{seq:1,recorded:p.entries[0].recorded,decision:"approved",device_prefix:client.device.slice(0,12),ticket_prefix:ticket.slice(0,12)}]);
      assert(!JSON.stringify(p).includes(ticket));
      const stored=JSON.stringify((await db.prepare("SELECT * FROM "+table).all()).results);
      for(const v of [ticket,client.device,old.proof.session_hash,"HISTORY_CANARY",resource])assert(!stored.includes(v));
      const writes=[];
      for(let i=0;i<49;i++){
        writes.push(db.prepare("UPDATE "+source+" SET ticket=?,state='pending',approval_session=NULL").bind(b64(randomBytes(32))));
        writes.push(db.prepare("UPDATE "+source+" SET state='denied',approval_session=?").bind(old.proof.session_hash));
      }
      await db.batch(writes);
      assert.deepEqual((await page(bob,other)).entries,[]);
      const all=[];
      let more=true;
      while(more){
        const part=await page(alice,fresh,all.at(-1)?.seq||0);
        assert.equal(part.entries.length,8);
        all.push(...part.entries);
        assert(all.length<=48);
        more=part.more;
      }
      assert.deepEqual(all.map(e=>e.seq),Array.from({length:48},(_,i)=>50-i));
      assert(all.every(e=>e.decision==="denied"));
      await db.prepare("UPDATE "+table+" SET recorded=unixepoch()-604800").run();
      assert.deepEqual((await page(alice,fresh)).entries,[]);
      await db.prepare("UPDATE "+source+" SET state='pending',approval_session=NULL").run();
      await db.prepare("UPDATE "+source+" SET state='denied',approval_session=?").bind(old.proof.session_hash).run();
      assert.equal((await db.prepare("SELECT count(*) AS n FROM "+table).first()).n,1);
    }
    await send("logout",{},old);
    for(const route of ["grants","streams"]){
      const body={history_nonce:b64(randomBytes(32)),before:0};
      await send(route+"/next",body,old,403);
      assert.equal((await send(route+"/next",body,fresh)).entries.length,1);
    }
    await db.prepare("UPDATE accounts SET disabled=1 WHERE id=?").bind(alice.id).run();
    for(const [queue,route] of [["catalog","grants"],["paid","streams"]]){
      const body={history_nonce:b64(randomBytes(32)),before:0};
      assert.equal((await db.prepare("SELECT count(*) AS n FROM decision_"+queue).first()).n,0);
      await send(route+"/next",body,fresh,403);
      await apply("history/remove-"+queue+".sql");
      await send(route+"/next",body,other,404);
    }
    console.log("Verified opt-in decision history, two isolated queues, bounded paging and cleanup in local D1.");
  }finally{await local.dispose()}
}

async function run(){
  const root=resolve(process.argv[2]||".");
  const bindings={AUDIENCE:site,REGISTRATION:"open",GRANT_STATE:"catalog-test",GRANT_GATEWAY:gateway,GRANT_PROVIDER:"openai",
    GRANT_ENVIRONMENT:"demo",GRANT_PUBLIC_KEY:issuerPublic,GRANT_SEED:issuer.privateKey.export({format:"jwk"}).d};
  const opts={d1Databases:["DB"],ratelimits:{AUTH_LIMIT:limit("11111"),GRANT_LIMIT:limit("11112")},
    outboundService:()=>{throw Error("unexpected outbound request")}};
  await checkHistory(root,bindings,opts);
  for(const policy of ["closed","approved","open"])await checkReadiness(root,opts,policy);
  const closed=new Miniflare(options(root,{AUDIENCE:site,REGISTRATION:"closed"},opts));
  try{
    for(const path of ["next","status"]){
      const reply=await closed.dispatchFetch(site+"/v1/grants/"+path,{method:"POST",body:"{}"});
      assert.equal(reply.status,404);
      assert.equal(reply.headers.get("cache-control"),"no-store");
    }
  }finally{await closed.dispose()}
  const team={GRANT_STATE:"catalog-team-test",GRANT_TEAM:resource};
  for(const conflict of [{GRANT_TEAM:resource},{GRANT_STATE:team.GRANT_STATE},
      {...team,GRANT_ENROLLMENT:"invite-test"},{...team,GRANT_WAG:"{}"},{...team,REVIEW_STATE:"paid-once-scoped"},
      {...team,GRANT_TEAM:b64(randomBytes(32))}]){
    const local=new Miniflare(options(root,{...bindings,...conflict},opts));
    try{
      for(const path of ["grants/request","streams/request"]){
        const res=await local.dispatchFetch(site+"/v1/"+path,{method:"POST",body:"{}",
          headers:{"content-type":"application/json","cf-connecting-ip":"192.0.2.7"}});
        const mismatch=conflict.GRANT_TEAM&&conflict.GRANT_TEAM!==resource;
        assert.equal(res.status,mismatch&&path==="grants/request"?503:404);
        await res.text();
      }
    }finally{await local.dispose()}
  }
  const legacy=new Miniflare(options(root,bindings,opts));
  try{
    const reply=await legacy.dispatchFetch(site+"/v1/grants/watch",{method:"POST",body:"{}"});
    assert.equal(reply.status,404);
  }finally{await legacy.dispose()}
  const mf=new Miniflare(options(root,{...bindings,GRANT_WATCH:"catalog-test"},opts));
  let count=0,counts=0,pages=0,windows=0,receipts=0;
  try{
    const db=await mf.getD1Database("DB");
    await migrate(db,root);
    const alice=user(),bob=user(),sa=session(alice),sb=session(bob),sa2=session(alice);
    const client=user(),other=user();
    const add=(owner,agent)=>db.prepare("INSERT INTO devices(owner,device,public_key) VALUES(?,?,?)").bind(owner.id,agent.device,agent.pub).run();
    async function call(path,data,session,status=200){
      const headers={"content-type":"application/json","cf-connecting-ip":path==="watch"?"192.0.2.4":path==="status"?"192.0.2.2":path==="next"?"192.0.2.3":"192.0.2.1"};
      if(Object.hasOwn(data,"position"))headers["cf-connecting-ip"]="192.0.2.5";
      if(Object.hasOwn(data,"unclaimed_nonce"))headers["cf-connecting-ip"]="192.0.2.6";
      if(session)headers.authorization="Bearer "+session.secret;
      const url=site+"/v1/"+(path==="session"||path==="logout"?path:"grants/"+path);
      const reply=await mf.dispatchFetch(url,{method:"POST",headers,body:JSON.stringify(data)});
      if(Object.hasOwn(data,"unclaimed_nonce"))receipts++;
      else if(Object.hasOwn(data,"position"))windows++;
      else if(Object.hasOwn(data,"list_nonce"))pages++;
      else if(Object.hasOwn(data,"count_nonce"))counts++;
      else count++;
      assert.equal(reply.headers.get("cache-control"),"no-store");
      const body=await reply.text();
      if(status)assert.equal(reply.status,status,path+" HTTP "+reply.status+" at "+count);
      for(const key of [sa.secret,sb.secret,sa2.secret,bindings.GRANT_SEED,data.secret,data.signature].filter(Boolean))assert(!body.includes(key));
      if(reply.status!==200){assert(!body.includes("sk1.")&&!body.includes("ticket"));return reply.status}
      return JSON.parse(body);
    }
    for(const [u,s] of [[alice,sa],[bob,sb],[alice,sa2]])assert.equal((await call("session",s.proof)).account_id,u.id);
    const nonce=()=>({count_nonce:b64(randomBytes(32))});
    async function summary(s,user,waiting){
      const query=nonce();
      assert.deepEqual(await call("next",query,s),{...query,owner:user.id,session_id:s.label,queue:"catalog",waiting});
    }
    const list=()=>({list_nonce:b64(randomBytes(32))});
    async function page(s,user,claims){
      const query=list();
      const entries=claims.map(({ticket,device,issued})=>({ticket,device,issued}))
        .sort((a,b)=>a.issued-b.issued||(a.device<b.device?-1:1)).slice(0,8);
      assert.deepEqual(await call("next",query,s),{...query,owner:user.id,session_id:s.label,queue:"catalog",entries});
    }
    async function watch(r,state){
      const query=r.watch();
      assert.deepEqual(await call("watch",query),{ticket:r.claim.ticket,nonce:query.nonce,state});
    }
    const a=request(alice,client),b=request(bob,other);
    await call("request",a.proof,null,403);
    await add(alice,client);await add(bob,other);
    await call("request",request(bob,client).proof,null,403);
    await call("request",{...a.proof,claim:{...a.claim,issued:now()-500}},null,403);
    await call("request",a.proof,sa,403);
    assert.equal((await call("request",a.proof)).state,"pending");
    await call("request",a.proof,null,403);
    await call("request",request(alice,client).proof,null,403);
    await call("next",{},sb,403);
    await call("next",{owner:alice.id},sa,403);
    await summary(sa,alice,1);
    await summary(sb,bob,0);
    await page(sa,alice,[a.claim]);
    await call("next",list(),sb,403);
    await call("next",list(),null,403);
    for(const bad of [{list_nonce:""},{...list(),ticket:a.claim.ticket},{...list(),...nonce()},{...list(),owner:bob.id}]){
      await call("next",bad,sa,403);
    }
    await call("next",nonce(),null,403);
    for(const bad of [{count_nonce:""},{...nonce(),ticket:a.claim.ticket},{...nonce(),owner:bob.id}]){
      await call("next",bad,sa,403);
    }
    await call("request",b.proof);
    await watch(a,"pending");
    const check=a.watch();
    for(const bad of [a.proof,{...check,signature:a.proof.signature},{...check,claim:b.claim},
        {...check,public_key:other.pub},{...check,nonce:b64(randomBytes(32))},a.watch(now()+120),
        a.watch(now()-60),a.watch(now(),"bad"),{...check,secret:a.pickup.secret},
        {...check,claim:{...a.claim,generation:null}},request(bob,client).watch(),Object.values(check)]){
      await call("watch",bad,null,403);
    }
    await call("watch",check,sa,403);
    await call("request",check,null,403);
    await call("collect",check,null,403);
    await watch(a,"pending");
    assert.deepEqual(await call("next",{},sa),a.claim);
    assert.deepEqual(await call("next",{},sb),b.claim);
    // Two devices on one account. Explicit lookup may jump the queue,
    // but must neither change its order nor fall back to another claim.
    const second=user(),c=request(alice,second);
    await add(alice,second);
    assert.equal((await call("request",c.proof)).state,"pending");
    await summary(sa2,alice,2);
    await page(sa2,alice,[a.claim,c.claim]);
    await page(sb,bob,[b.claim]);
    await summary(sb,bob,1);
    // Exercise the real SQL boundary and exclude old targets and expired rows.
    await db.prepare(`WITH RECURSIVE ids(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM ids WHERE n<101)
      INSERT INTO devices(owner,device,public_key) SELECT ?1,'fixture/'||n,'fixture' FROM ids`).bind(bob.id).run();
    await db.prepare(`INSERT INTO catalog_grants(owner,device,ticket,resource,issued,expires,state)
      SELECT d.owner,d.device,g.ticket,g.resource,g.issued,g.expires,'pending' FROM devices d
      JOIN catalog_grants g ON d.owner=g.owner WHERE d.owner=?1 AND d.device LIKE 'fixture/%'`).bind(bob.id).run();
    await summary(sb,bob,100);
    await db.prepare("UPDATE catalog_grants SET resource=?1 WHERE owner=?2 AND device LIKE 'fixture/%'")
      .bind(b64(randomBytes(32)),bob.id).run();
    await summary(sb,bob,1);
    await db.prepare(`UPDATE catalog_grants SET resource=(SELECT resource FROM catalog_grants WHERE owner=?1 AND device=?2),
      issued=unixepoch()-180,expires=unixepoch() WHERE owner=?1 AND device LIKE 'fixture/%'`).bind(bob.id,other.device).run();
    await summary(sb,bob,1);
    await db.prepare("DELETE FROM devices WHERE owner=?1 AND device LIKE 'fixture/%'").bind(bob.id).run();
    const first=await call("next",{},sa);
    assert([a.claim.ticket,c.claim.ticket].includes(first.ticket));
    const later=first.ticket===a.claim.ticket?c.claim:a.claim;
    const lookup={ticket:later.ticket};
    assert.deepEqual(await call("next",lookup,sa),later);
    assert.deepEqual(await call("next",{},sa),first);
    for(const invalid of [[later.ticket],{ticket:""},{ticket:null},{ticket:"cg-"+later.ticket},
        {...lookup,owner:alice.id},{ticket:b.claim.ticket},{ticket:b64(randomBytes(32))}]){
      await call("next",invalid,sa,403);
    }
    await call("next",lookup,sb,403);
    await call("next",lookup,null,403);
    // Legacy catalog rows are unique by owner/device, not ticket.
    const replaceTicket=id=>db.prepare("UPDATE catalog_grants SET ticket=? WHERE owner=? AND device=?")
      .bind(id,alice.id,second.device).run();
    await replaceTicket(a.claim.ticket);
    await call("next",list(),sa,403);
    await call("next",{ticket:a.claim.ticket},sa,403);
    await replaceTicket(c.claim.ticket);
    await db.prepare("UPDATE devices SET revoked=1 WHERE owner=? AND device=?").bind(alice.id,second.device).run();
    await call("next",{ticket:c.claim.ticket},sa,403);
    await summary(sa,alice,1);
    await page(sa,alice,[a.claim]);
    await call("watch",c.watch(),null,403);
    assert.deepEqual(await call("next",{},sa),a.claim);
    await call("collect",{...a.pickup,secret:b.pickup.secret},null,403);
    assert.equal((await call("collect",a.pickup)).state,"pending");
    const query=({ticket,device,issued},withdraw=false)=>({ticket,device,issued,withdraw});
    const q=query(a.claim,true);
    await call("status",q,sa,403); // pending
    const unclaimed=(position={direction:"first"})=>({unclaimed_nonce:b64(randomBytes(32)),position});
    async function lookupActive(session,user,expected,position,more=false){
      const request=unclaimed(position);
      const result=await call("next",request,session);
      assert(Buffer.byteLength(JSON.stringify(result))<=2048);
      const entries=expected.map(({ticket,device,issued},i)=>{
        const {approved_until}=result.entries[i];
        assert(approved_until>now()&&approved_until<=now()+60&&approved_until<=issued+180);
        return {ticket,device,issued,approved_until};
      });
      assert.deepEqual(result,{...request,owner:user.id,session_id:session.label,target,entries,more});
    }
    await lookupActive(sa,alice,[]);
    const decision=a.decide(alice,sa);
    await call("decide",decision,sb,403);
    await call("decide",decision,sa2,403);
    await call("decide",a.decide(bob,sa),sa,403);
    await call("decide",{...decision,approve:false},sa,403);
    await call("decide",{...decision,claim:b.claim},sa,403);
    await call("decide",{...decision,claim:{...a.claim,target:{...target,provider:"anthropic"}}},sa,403);
    assert.equal((await call("decide",decision,sa)).state,"approved");
    await summary(sa,alice,0);
    await lookupActive(sa,alice,[a.claim]);
    await lookupActive(sa2,alice,[]);
    await lookupActive(sb,bob,[]);
    await call("next",unclaimed(),null,403);
    for(const wrong of [{...unclaimed(),withdraw:true},{...unclaimed(),unclaimed_nonce:"invalid"},
      {...unclaimed(),owner:alice.id},unclaimed({direction:"before",device:a.claim.device,issued:a.claim.issued})]){
      await call("next",wrong,sa,403);
    }
    await call("next",list(),sa,403);
    await call("decide",a.decide(alice,sa,false),sa,403);
    await call("next",{},sa,403);
    await call("next",{ticket:a.claim.ticket},sa,403);
    for(const who of [null,sb,sa2])await call("status",q,who,403);
    for(const wrong of [Object.values(q),{...q,extra:true},{...q,ticket:b.claim.ticket},
      {...q,device:b.claim.device},{...q,issued:q.issued-1},{...q,issued:now()+600}]){
      await call("status",wrong,sa,403);
    }
    await db.prepare("UPDATE catalog_grants SET resource=? WHERE owner=?").bind(b.claim.ticket,alice.id).run();
    await call("status",q,sa,403);
    await lookupActive(sa,alice,[]);
    await db.prepare("UPDATE catalog_grants SET resource=? WHERE owner=?").bind(resource,alice.id).run();
    assert.deepEqual(await call("status",query(a.claim),sa),{ticket:q.ticket,state:"approved"});
    await watch(a,"approved");
    await watch(a,"approved");
    const results=await Promise.all([1,2].map(()=>call("collect",a.pickup,null,0)));
    assert.equal(results.filter(v=>v===403).length,1);
    const token=results.find(v=>typeof v==="string");
    for(const withdraw of [false,true]){
      assert.deepEqual(await call("status",query(a.claim,withdraw),sa),{ticket:q.ticket,state:"collected"});
    }
    await watch(a,"collected");
    await lookupActive(sa,alice,[]);
    const parts=token.split(".");
    assert.equal(parts.length,3);assert.equal(parts[0],"sk1");
    assert(verify(null,Buffer.from(parts.slice(0,2).join(".")),issuer.publicKey,Buffer.from(parts[2],"base64url")));
    const claims=JSON.parse(Buffer.from(parts[1],"base64url"));
    assert.deepEqual(claims,{v:1,gid:"cg-"+a.claim.ticket,env:"demo",aud,p:["openai"],iat:claims.iat,exp:claims.exp});
    assert(claims.exp>claims.iat&&claims.exp<=claims.iat+60&&claims.exp<=a.claim.issued+180);
    await call("collect",a.pickup,null,403);
    await call("request",a.proof,null,403);
    assert.equal((await call("decide",b.decide(bob,sb,false),sb)).state,"denied");
    assert.equal((await call("collect",b.pickup)).state,"denied");
    await watch(b,"denied");
    await call("decide",b.decide(bob,sb),sb,403);
    for(const race of [false,true]){
      const device=user(),r=request(alice,device),cancel=query(r.claim,true);
      await add(alice,device);
      await call("request",r.proof);
      await call("decide",r.decide(alice,sa),sa);
      const pickup=()=>call("collect",r.pickup);
      const withdraw=()=>call("status",cancel,sa);
      const [receipt,payload]=race?await Promise.all([withdraw(),pickup()]):[await withdraw(),await pickup()];
      const collected=typeof payload==="string";
      if(collected)assert(race&&payload.startsWith("sk1."));
      else assert.deepEqual(payload,{ticket:cancel.ticket,state:"denied"});
      assert.deepEqual(receipt,{ticket:cancel.ticket,state:collected?"collected":"withdrawn"});
      assert.deepEqual(await withdraw(),{ticket:cancel.ticket,state:collected?"collected":"denied"});
      await call("decide",r.decide(alice,sa),sa,403);
      await lookupActive(sa,alice,[]);
    }
    for(const kind of ["client","session","account","expiry"]){
      const c=user(),u=user(),s=session(u),r=request(u,c);
      await call("session",s.proof);await add(u,c);
      await call("request",r.proof);
      await call("decide",r.decide(u,s),s);
      if(kind==="session")await call("logout",{},s);
      else await db.prepare(({client:"UPDATE devices SET revoked=1 WHERE owner=?",account:"UPDATE accounts SET disabled=1 WHERE id=?",
        expiry:"UPDATE catalog_grants SET approved_until=unixepoch() WHERE owner=?"})[kind]).bind(u.id).run();
      if(kind==="session"||kind==="account"){
        await call("next",nonce(),s,403);
        await call("next",list(),s,403);
      }
      if(kind==="session"||kind==="account")await call("next",unclaimed(),s,403);
      else await lookupActive(s,u,[]);
      if(kind==="session"||kind==="account")await call("status",query(r.claim,true),s,403);
      else assert.equal((await call("status",query(r.claim),s)).state,"inactive");
      if(kind==="client"||kind==="account")await call("watch",r.watch(),null,403);
      else await watch(r,"inactive");
      await call("collect",r.pickup,null,403);
    }
    // Equal issue times, exactly six entries per page. An already collected
    // boundary must not prevent the next query from seeing the last entry.
    const activeRows=[], activeAt=now()-2;
    for(let i=0;i<7;i++){
      const device=user(),ticket=b64(randomBytes(32));
      await add(alice,device);
      await db.prepare(`INSERT INTO catalog_grants(owner,device,ticket,resource,issued,expires,state,approval_session,approved_until)
        SELECT owner,?1,?2,resource,?3,?3+180,'approved',approval_session,unixepoch()+60 FROM catalog_grants
        WHERE owner=?4 AND device=?5`).bind(device.device,ticket,activeAt,alice.id,client.device).run();
      activeRows.push({ticket,device:device.device,issued:activeAt});
    }
    activeRows.sort((a,b)=>a.device<b.device?-1:1);
    await lookupActive(sa,alice,activeRows.slice(0,6),undefined,true);
    await db.prepare("UPDATE catalog_grants SET state='collected' WHERE owner=? AND device=?")
      .bind(alice.id,activeRows[5].device).run();
    await lookupActive(sa,alice,activeRows.slice(6),{direction:"after",device:activeRows[5].device,issued:activeAt});
    const batch=[];
    const issued=now()-15;
    for(let i=0;i<18;i++){
      const device=user(),r=request(alice,device);
      r.claim.issued=issued;
      await add(alice,device);
      await db.prepare(`INSERT INTO catalog_grants(owner,device,ticket,resource,issued,expires,state)
        SELECT owner,?1,?2,resource,?3,?3+180,'pending' FROM catalog_grants WHERE owner=?4 AND device=?5`)
        .bind(device.device,r.claim.ticket,r.claim.issued,alice.id,client.device).run();
      batch.push(r.claim);
    }
    await page(sa,alice,batch);
    const all=batch.map(({ticket,device,issued})=>({ticket,device,issued})).sort((a,b)=>a.device<b.device?-1:1);
    const firstPage={direction:"first"};
    const boundary=(direction,{issued,device})=>({direction,issued,device});
    const readPage=async(position,entries,more)=>{
      const query={...list(),position};
      const page={owner:alice.id,session_id:sa.label,list_nonce:query.list_nonce,queue:"catalog",entries};
      assert.deepEqual(await call("next",query,sa),{page,position,more});
    };
    await readPage(firstPage,all.slice(0,8),true);
    const next=boundary("after",all[7]);
    await readPage(next,all.slice(8,16),true);
    await readPage(boundary("after",all[15]),all.slice(16),false);
    await readPage(boundary("before",all[16]),all.slice(8,16),true);
    await readPage(boundary("before",all[8]),all.slice(0,8),false);
    // Both a prior row and the cursor itself disappear before the next read.
    await db.prepare("UPDATE devices SET revoked=1 WHERE owner=?1 AND device=?2").bind(alice.id,all[0].device).run();
    await db.prepare("UPDATE catalog_grants SET issued=unixepoch()-180,expires=unixepoch() WHERE owner=?1 AND device=?2")
      .bind(alice.id,all[7].device).run();
    await readPage(next,all.slice(8,16),true);
    await readPage(boundary("before",all[8]),all.slice(1,7),false);
    // Newer row sorts after all prior same-second requests even if its device sorts first.
    await db.prepare("UPDATE catalog_grants SET issued=?1,expires=?1+180 WHERE owner=?2 AND device=?3")
      .bind(issued+1,alice.id,all[1].device).run();
    await readPage(boundary("after",all[15]),[...all.slice(16),{...all[1],issued:issued+1}],false);
    for(const position of [null,"first",{},[next],{...next,device:""},{...next,issued:-1},{...next,issued:0},
        {...next,direction:"jump"},{...next,owner:bob.id},{...firstPage,device:all[0].device}]){
      await call("next",{...list(),position},sa,403);
    }
    await call("next",{...list(),position:next},null,403);
    await call("next",{...list(),position:next},sb,403);
    console.log("Verified "+windows+" catalog page requests with changing membership.");
    console.log("Verified "+pages+" isolated catalog inbox requests.");
    const rows=JSON.stringify((await db.prepare("SELECT * FROM catalog_grants").all()).results);
    assert(!rows.includes("sk1.")&&!rows.includes(a.pickup.secret)&&!rows.includes(sa.secret));
    if(process.argv[3])await read(token,a.claim.ticket,resolve(process.argv[3]));
    console.log("Verified "+counts+" scoped catalog count requests.");
    console.log("Verified "+receipts+" unclaimed catalog receipt requests.");
    console.log("Verified "+count+" isolated account and catalog grant requests.");
  }finally{await mf.dispose()}
}
run().catch(e=>{console.error(e);process.exitCode=1});
