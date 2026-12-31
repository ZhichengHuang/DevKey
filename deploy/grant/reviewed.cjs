// The Rust client can only contact the account service. The private gateway
// is a separate workerd service, connected by an actual service binding.
// All provider egress is intercepted. No real phone, key or charge is used.
const assert=require("node:assert/strict");
const {Miniflare,Response,convertV4MiniflareOptions}=require("miniflare");
const {resolve}=require("node:path");
const {readFileSync,readdirSync}=require("node:fs");
const {createServer}=require("node:http");
const {sign,generateKeyPairSync,randomBytes}=require("node:crypto");
const {spawn,spawnSync,execFileSync}=require("node:child_process");
const {once}=require("node:events");
// Base64url tickets can contain "OK". Compare the complete response
// contract so a ticket cannot be mistaken for generated text and even a
// non-OK answer or an extra field fails the test.
function assertDenied(reply,ticket){
  if(reply.status===403){
    assert.equal(reply.body,"Account or session unavailable");
    return;
  }
  assert.equal(reply.status,200);
  assert.deepEqual(JSON.parse(reply.body),{ticket,state:"denied"});
}

module.exports=async function({recoverReceipt,accounts,edge,worker,issuer,limit,owner,site,b64,hash,pub,signature,ui,cli,compile}){
  const ticket="OK"+"A".repeat(41);
  const denied=fields=>({status:200,body:JSON.stringify({ticket,state:"denied",...fields})});
  assertDenied(denied({}),ticket);
  for(const fields of [{answer:"OK"},{answer:"other"},{ticket:"wrong"},{state:"approved"}]){
    assert.throws(()=>assertDenied(denied(fields),ticket),assert.AssertionError);
  }
  assert.throws(()=>assertDenied({status:403,body:"unexpected output"},ticket),assert.AssertionError);
  console.log("Verified exact denial receipts with an OK-bearing ticket and rejected extra output.");
  const test=compile(".",["test","--no-run"]);
  const endpoints={
    ark:"https://ark.cn-beijing.volces.com/api/v3/chat/completions",
    openai:"https://api.openai.com/v1/chat/completions",xai:"https://api.x.ai/v1/chat/completions",
    openrouter:"https://openrouter.ai/api/v1/chat/completions",deepseek:"https://api.deepseek.com/v1/chat/completions"
  };
  const cases=[...Object.keys(endpoints),"race","deny","off","no-access","disable","logout","expired","in-flight","truncated","revoked","device","account","retire","withdraw","withdraw-race","wrong-key","no-store","reused-key","no-cleanup"];
  cases.push("live-openai","live-openrouter","live-xai","live-deepseek","live-ark","live-empty","live-missing","live-paused",
    "live-block","live-pause-flight","live-block-flight","live-version-flight","live-wrong-model","live-dual","live-typo","live-future","live-midstream");
  // Exercise the actual issuer and private gateway together and in both
  // mixed-version orders. The phone always approves the original operation.
  for(const prefix of ["","live-"]){
    for(const name of [...Object.keys(endpoints),"legacy-issuer","legacy-edge"]){
      cases.push("scoped-"+prefix+name);
    }
  }
  cases.push("scoped-revoked","scoped-live-midstream","scoped-disable");
  cases.unshift("budget-downgrade","budget-xai","budget-deny","budget-withdraw","budget-logout","budget-truncated","budget-revoked");
  cases.unshift("finance-xai","finance-deny","finance-withdraw","finance-logout","finance-retire","finance-device","finance-expired","finance-in-flight");
  for(const testCase of cases) {
    const finance=testCase.startsWith("finance-")?require("./finance.cjs")({site,b64,hash,ui,cli}):null;
    const budget=!!finance||testCase.startsWith("budget-");
    const scoped=budget||testCase.startsWith("scoped-"),scenario=testCase.replace(/^(finance|budget|scoped)-/,"");
    const live=scenario.startsWith("live-"),route=scenario.replace(/^live-/,"");
    const scopedIssuer=scoped&&route!=="legacy-issuer",scopedEdge=scoped&&route!=="legacy-edge";
    const useKV=!live||["live-dual","live-typo"].includes(scenario);
    const provider=endpoints[route]?route:"openai",model=provider==="openrouter"?"org/example-text":"example-text";
    const target={gateway:"catalog.example.org",environment:"demo",provider,issuer:issuer.publicKey.export({format:"jwk"}).x};
    const audience="https://"+target.gateway+"/"+provider+(provider==="ark"?"/api/v3/chat/completions":"/v1/chat/completions");
    const field=provider==="openai"?"max_completion_tokens":"max_tokens";
    const prompt="只回复 OK";
    const declared=budget||scenario==="xai"||scenario==="deny";
    const details={title:"生成测试",spend:{limitUsd:1.50,estimateUsd:0.11,services:[provider]}};
    const generation={text:prompt,model,max_tokens:32,...(declared?{details}:{})};
    if(declared){
      const check=(body,valid)=>{
        const result=spawnSync(cli,["check-text-json",provider,model,"32"],{input:JSON.stringify(body),encoding:"utf8"});
        assert.equal(result.status===0,valid);
        if(valid)assert.deepEqual(JSON.parse(result.stdout),{localOnly:true,inputValid:true,submitted:false,spendEnforced:false});
        else assert.equal(result.stdout,"");
        assert(!result.stderr.includes(prompt)&&!result.stderr.includes(details.title));
      };
      check({text:prompt,details},true);
      for(const d of [null,{}, {title:"a\nb"}, {spend:{limitUsd:0.001}}, {spend:{limitUsd:0.01,estimateUsd:1}},
        {spend:{limitUsd:1,services:["a","a"]}}, {title:"测".repeat(80),spend:{limitUsd:1,services:Array.from({length:20},(_,i)=>"a".repeat(38)+i)}}]){
        check({text:prompt,details:d},false);
      }
      check({text:prompt,model,details},false);
    }
    const wire={[field]:32,messages:[{content:prompt,role:"user"}],model,stream:true};
    let success=Boolean(endpoints[route])||scenario==="race";
    let billed=success||scenario==="live-midstream"||scenario.endsWith("-flight")||scenario==="in-flight"||scenario==="truncated";
    const early=["downgrade","no-access","off","no-store","reused-key","no-cleanup"].includes(scenario);
    const state=finance?"paid-once-dual":budget&&scenario!=="downgrade"?"paid-once-budget":
      scenario==="off"?"disabled":scopedIssuer?"paid-once-scoped":"paid-once";
    // Keep the same-day assertions away from a real UTC rollover. The
    // disposable ledger exercises rollover explicitly after the race.
    const toMidnight=86400000-Date.now()%86400000;
    if(budget&&toMidnight<=65000)await new Promise(done=>setTimeout(done,toMidnight+1000));
    const storage=scenario==="reused-key"?issuer.privateKey.export({format:"jwk"}).d:b64(randomBytes(32));
    let query,db,kv,spent,release,code,locator,calls=0,requests=0,enrollment,gid,problem;
    const managePaid=testCase==="scoped-disable";
    const account=worker(accounts,{...(managePaid?{REVIEW_CLIENT_MANAGERS:owner}:{}),AUDIENCE:site,REGISTRATION:"open",REVIEW_STATE:state,...(finance?{REVIEW_OWNER:finance.owner}:{}),
      REVIEW_CLEANUP:scenario==="no-cleanup"?"off":"expired-only",
      ...(scenario==="no-store"?{}:{REVIEW_STORE_KEY:storage}),
      REVIEW_GATEWAY:target.gateway,REVIEW_ENVIRONMENT:target.environment,REVIEW_PROVIDER:provider,
      REVIEW_MODEL:model,REVIEW_PUBLIC_KEY:target.issuer,REVIEW_SEED:scenario==="wrong-key"?b64(randomBytes(32)):issuer.privateKey.export({format:"jwk"}).d},
      {name:"account",routes:["accounts.example.org/*"],d1Databases:{DB:"accounts"},
        ratelimits:{AUTH_LIMIT:limit("20101"),REVIEW_LIMIT:limit("20102")},serviceBindings:{REVIEW_GATEWAY_SERVICE:"gateway"},
        outboundService:()=>{throw Error("unexpected account egress")}});
    const gateway=worker(edge,{GATEWAY_HOST:target.gateway,ENVIRONMENT:"demo",CHAT_MODEL:model,
      ...(live?{REVIEW_REVOCATION:scenario==="live-typo"?"d1-typo":"d1-live"}:{}),
      REVIEW_CLEANUP:"expired-only",CATALOG_STATE:(scopedEdge?"scoped-":"")+"review-chat-"+(provider==="openai"?"stream":provider),REVIEW_ISSUER_ED25519:target.issuer,
      ["REVIEW_STREAM_"+provider.toUpperCase()+"_API_KEY"]:"only_synthetic_secret"},
      {name:"gateway",routes:["catalog.example.org/*"],d1Databases:{REVIEW_SPENT:"spent"},kvNamespaces:useKV?["REVOCATIONS"]:[],
        ratelimits:{CHAT_LIMIT:limit("20103"),INGRESS_LIMIT:limit("20104")},
        outboundService:async req=>{
          calls++;
          assert.equal(req.url,endpoints[provider]);assert.equal(req.method,"POST");
          assert.equal(req.headers.get("authorization"),"Bearer only_synthetic_secret");
          assert.deepEqual(await req.json(),wire);
          if(scenario==="in-flight")await post("logout",{},true,200,finance?.token);
          if(scenario==="live-pause-flight")assert.equal((await control("pause")).enabled,0);
          if(scenario==="live-block-flight")assert.equal((await control("block",query.ticket)).ticket,query.ticket);
          if(scenario==="live-version-flight")await spent.prepare("UPDATE review_control SET version=lower(hex(randomblob(16)))").run();
          const delta=(content,finish_reason=null)=>"data: "+JSON.stringify({choices:[{index:0,delta:{content},finish_reason}]})+"\n\n";
          if(scenario==="live-midstream"){
            return new Response(new ReadableStream({start(controller){
              controller.enqueue(Buffer.from(delta("first🙂")));
              release=()=>{controller.enqueue(Buffer.from(delta("late","stop")+"data: [DONE]\n\n"));controller.close()};
            }}),{headers:{"content-type":"text/event-stream"}});
          }
          return new Response(delta("O")+delta("K","stop")+(scenario==="truncated"?"":"data: [DONE]\n\n"),
            {headers:{"content-type":"text/event-stream"}});
        }});
    const runtime=new Miniflare(convertV4MiniflareOptions({workers:[account,gateway],host:"127.0.0.1",cf:false}));
    const raw=Buffer.alloc(32,2),secret=b64(raw),timestamp=Math.floor(Date.now()/1000);
    const session_hash=hash("devkey.session.secret.v1\0",site,"\0",raw);
    const post=async(path,value,auth,status,bearer=secret)=>{
      const headers={"content-type":"application/json","cf-connecting-ip":"192.0.2.18"};
      if(auth)headers.authorization="Bearer "+bearer;
      const response=await runtime.dispatchFetch(site+"/v1/"+path,{method:"POST",headers,body:JSON.stringify(value)});
      const body=await response.text();
      assert(!/sk1[.]|only_synthetic_secret/.test(body)&&!body.includes(secret));
      if(status)assert.equal(response.status,status,scenario+" "+path+" status "+response.status);
      return {status:response.status,body};
    };
    const summary=async waiting=>{
      const count_nonce=b64(randomBytes(32));
      const session_id=b64(Buffer.from(hash("devkey.session.label.v1\0",site,"\0",Buffer.from(session_hash,"base64url")),"base64url").subarray(0,16));
      const reply=await post("streams/next",{count_nonce},true,200);
      assert.deepEqual(JSON.parse(reply.body),{owner,session_id,count_nonce,queue:"paid",waiting});
    };
    const unclaimed=async (rows=[],session=raw,position={direction:"first"},more=false)=>{
      const unclaimed_nonce=b64(randomBytes(32));
      const sessionHash=hash("devkey.session.secret.v1\0",site,"\0",session);
      const session_id=b64(Buffer.from(hash("devkey.session.label.v1\0",site,"\0",Buffer.from(sessionHash,"base64url")),"base64url").subarray(0,16));
      const reply=await post("streams/next",{unclaimed_nonce,position},true,200,b64(session));
      const page=JSON.parse(reply.body);
      const entries=rows.map(({ticket,device,issued},i)=>{
        const {approved_until}=page.entries[i];
        assert(approved_until>issued&&approved_until<=issued+180);
        return {ticket,device,issued,approved_until};
      });
      assert.deepEqual(page,{owner,session_id,queue:"paid",unclaimed_nonce,position,entries,more});
    };
    const sql=(op,...args)=>execFileSync(cli,[op,site,owner,enrollment.device,...args],{encoding:"utf8",input:JSON.stringify(enrollment),timeout:5000}).trim();
    const control=(...args)=>spent.prepare(execFileSync(cli,["control-text",model,...args],
      {encoding:"utf8",input:JSON.stringify({site,owner,target}),timeout:5000}).trim()).first();
    async function exerciseGateway(replay,override){
      // Only the test issuer can construct this internal request.
      const now=Math.floor(Date.now()/1000);
      const p=scopedEdge?[provider,"devkey-reviewed-text-v1"]:[provider];
      const payload={v:1,gid,env:"demo",p,aud:audience,iat:now,exp:now+55,...override};
      const prefix="sk1."+b64(JSON.stringify(payload));
      const bearer=prefix+"."+b64(sign(null,Buffer.from(prefix),issuer.privateKey));
      const response=await runtime.dispatchFetch(audience,{method:"POST",body:JSON.stringify(replay?wire:{...wire,[field]:31}),
        headers:{"content-type":"application/json",authorization:"Bearer "+bearer}});
      if(scenario==="live-midstream"){
        // Consume a synthetically signed ticket with the gateway directly.
        // Do not send the second chunk until the first one actually arrives.
        assert.equal(response.status,200);
        const reader=response.body.getReader(),first=await reader.read();
        assert(!first.done&&Buffer.from(first.value).toString().includes("first🙂"));
        assert.equal((await control("block",query.ticket)).ticket,query.ticket);
        release();
        let tail="";
        for(;;){
          const next=await reader.read();
          if(next.done)break;
          tail+=Buffer.from(next.value).toString();
        }
        assert(tail.includes("gateway_error")&&!/late|DONE|only_synthetic_secret|stop/.test(tail));
        console.log("Verified live D1 revocation after the first gateway stream chunk.");
        return;
      }
      await response.text();assert.equal(response.status,403,replay?"gateway replay":"different body");
    }
    const server=createServer(async(req,res)=>{
      try{
        requests++;
        assert.equal(req.method,"POST");assert(!req.headers.authorization);
        const path=requests===1?"streams/request":"streams/collect";
        assert.equal("https://"+req.url.slice(1),site+"/v1/"+path);
        const chunks=[];for await(const chunk of req)chunks.push(chunk);
        const data=JSON.parse(Buffer.concat(chunks)),c=data.claim;
        assert.deepEqual(c.generation,generation);assert.deepEqual(c.target,target);
        assert.equal(c.owner,owner);let reply;
        if(requests===1){
          enrollment={site,owner,device:c.device,public_key:data.public_key};
          assert.equal((await db.prepare(sql("enroll")).first()).device,c.device);
          if(scenario!=="no-access")assert.equal((await db.prepare(sql("enable-text")).first()).device,c.device);
          gid="rg-"+c.ticket+"."+hash("devkey.reviewed.body.v1\0",JSON.stringify(wire));
          const base=hash(["devkey.stream.resource.v1",site,audience,"demo",target.issuer,JSON.stringify(wire)].join("\0"));
          const canonical=[Buffer.from(details.title).toString("base64"),150,11,provider].join("\n");
          const resource=declared?hash(["devkey.stream.resource.v2",base,canonical].join("\0")):base;
          if(declared){
            const missing={...c,generation:{text:prompt,model,max_tokens:32}};
            await post(path,{...data,claim:missing},false,403);
            const positional={...c,generation:{...generation,details:[details.title,details.spend]}};
            await post(path,{...data,claim:positional},false,403);
          }
          const msg=["devkey.stream.request.v1",site,owner,c.device,c.ticket,c.issued,resource].join("\n");
          // Independent encoding of the same pending claim. The phone must
          // still look up its exact ticket and sign a separate decision.
          const digest=hash("devkey.generation.lookup.claim.v1\0",msg);
          const binding=hash(["devkey.generation.lookup.account.v1",site,owner,c.ticket,c.issued,digest].join("\0"));
          locator=`devkey-pair://generation/v1/${c.issued}/${c.ticket}/${digest}/${binding}`;
          const short=hash("devkey.cloud.check.v1\0",msg);code=short.slice(0,6)+"-"+short.slice(6,12);
          reply=await post(path,data,false,scenario==="off"?404:scenario==="no-store"?503:early?403:200);
          const row=await db.prepare("SELECT resource,details FROM review_requests").first();
          if(early)assert.equal(row,null);
          else{
            assert.match(row.details,/^dk1\.[A-Za-z0-9_-]{1419}$/);
            assert(!row.details.includes(prompt)&&!row.details.includes(model));
            assert.notEqual(row.resource,resource);
            if(declared)assert(!row.details.includes(details.title)&&!locator.includes(details.title));
            await post(path,data,false,403);
            if(scenario==="openai"){
              await summary(1);
              const list=async status=>{
                const list_nonce=b64(randomBytes(32));
                const {device,ticket,issued}=c;
                const reply=await post("streams/next",{list_nonce},true,status);
                assert(!reply.body.includes(prompt));
                if(status===200){
                  const session_id=b64(Buffer.from(hash("devkey.session.label.v1\0",site,"\0",Buffer.from(session_hash,"base64url")),"base64url").subarray(0,16));
                  assert.deepEqual(JSON.parse(reply.body),{owner,session_id,list_nonce,queue:"paid",entries:[{device,ticket,issued}]});
                }
              };
              await list(200);
              const original={device:c.device,ticket:c.ticket,issued:c.issued};
              const more=async(position,status,entries=[original],hasMore=false)=>{
                const list_nonce=b64(randomBytes(32));
                const reply=await post("streams/next",{list_nonce,position},true,status);
                assert(!reply.body.includes(prompt));
                if(status===200){
                  const session_id=b64(Buffer.from(hash("devkey.session.label.v1\0",site,"\0",Buffer.from(session_hash,"base64url")),"base64url").subarray(0,16));
                  const page={owner,session_id,list_nonce,queue:"paid",entries};
                  assert.deepEqual(JSON.parse(reply.body),{page,position,more:hasMore});
                }
              };
              await more({direction:"first"},200);
              for(const [direction,delta] of [["before",1],["after",-1]]){
                await more({direction,device:c.device,issued:c.issued+delta},200);
                await more({direction,device:c.device,issued:c.issued},403);
              }
              // Independent metadata-only rows must not trigger full review or provider egress.
              const earlier=[];
              for(let i=0;i<9;i++){
                const device=b64(randomBytes(32)),ticket=b64(randomBytes(32)),issued=c.issued-10+i;
                await db.prepare("INSERT INTO devices(owner,device,public_key) VALUES(?,?,?)").bind(owner,device,"fixture").run();
                await db.prepare("INSERT INTO review_access(owner,device,enabled) VALUES(?,?,1)").bind(owner,device).run();
                await db.prepare(`INSERT INTO review_requests(owner,device,ticket,resource,issued,expires,state)
                  VALUES(?1,?2,?3,?4,?5,?5+180,'pending')`).bind(owner,device,ticket,resource,issued).run();
                earlier.push({device,ticket,issued});
              }
              await more({direction:"first"},200,earlier.slice(0,8),true);
              const anchor=(direction,{device,issued})=>({direction,device,issued});
              await more(anchor("after",earlier[7]),200,[earlier[8],original]);
              await more(anchor("before",original),200,earlier.slice(1),true);
              await db.prepare("UPDATE review_access SET enabled=0 WHERE device=?").bind(earlier[8].device).run();
              await more(anchor("after",earlier[7]),200);
              await db.prepare("UPDATE review_requests SET state='approved',approval_session=?,approved_until=unixepoch()+60 WHERE ticket<>?")
                .bind(session_hash,c.ticket).run();
              await unclaimed(earlier.slice(0,6),raw,{direction:"first"},true);
              const after=anchor("after",earlier[5]);
              await unclaimed(earlier.slice(6,8),raw,after);
              await db.prepare("UPDATE review_requests SET state='spent' WHERE ticket=?").bind(earlier[5].ticket).run();
              await unclaimed(earlier.slice(6,8),raw,after);
              await db.prepare("UPDATE review_access SET enabled=0 WHERE device=?").bind(earlier[6].device).run();
              await unclaimed([earlier[7]],raw,after);
              console.log("Verified unclaimed paid paging after collection and access changes.");
              await db.prepare("DELETE FROM devices WHERE owner=? AND public_key='fixture'").bind(owner).run();
              assert.equal(calls,0);
              await post("streams/next",{list_nonce:b64(randomBytes(32)),ticket:c.ticket},true,403);
              await post("streams/next",{count_nonce:b64(randomBytes(32)),ticket:c.ticket},true,403);
              await db.prepare("UPDATE review_access SET enabled=0").run();
              await summary(0);
              await list(403);
              await more({direction:"first"},403);
              console.log("Verified both paid inbox page boundaries and access revocation.");
              await db.prepare("UPDATE review_access SET enabled=1").run();
              // Reject a legacy row, altered ciphertext, and a swapped lookup.
              const edit=async(value,digest)=>db.prepare("UPDATE review_requests SET details=?, resource=?")
                .bind(value,digest).run();
              for(const [value,digest] of [[JSON.stringify(c.generation),resource],
                [row.details.slice(0,90)+(row.details[90]==="A"?"B":"A")+row.details.slice(91),row.resource],
                [row.details,resource]]){
                await edit(value,digest);
                await list(200);
                await summary(1); // count metadata only, full review must still reject
                const rejected=await post("streams/next",{},true,403);
                assert(!rejected.body.includes(prompt));
              }
              await edit(row.details,row.resource);
              console.log("Verified paid inbox metadata isolation before full review.");
              console.log("Verified encrypted D1 review and rejection of plaintext, tampered and swapped rows.");
            }
          }
        }else if(requests===2&&finance){
          reply=await post(path,data,false,200);
          assert.equal(JSON.parse(reply.body).state,"pending");
          query=await finance.approve({db,post,data,scenario,calls:()=>calls});
        }else if(requests===2){
          reply=await post(path,data,false,200);assert.equal(JSON.parse(reply.body).state,"pending");
          if(scenario==="account"){
            const pair=generateKeyPairSync("ec",{namedCurve:"prime256v1"}),other=randomBytes(32);
            const public_key=pair.publicKey.export({format:"der",type:"spki"}).subarray(-65).toString("base64");
            const digest=hash("devkey.session.secret.v1\0",site,"\0",other);
            const message=["devkey.session.v1",site,"enroll",public_key,digest,timestamp].join("\n");
            const proof=sign("sha256",Buffer.from(message),pair.privateKey).toString("base64");
            await post("session",{timestamp,session_hash:digest,enroll:true,public_key,signature:proof},false,200);
            const denied=await post("streams/next",{ticket:c.ticket},true,403,b64(other));
            assert(!denied.body.includes(prompt));
          }
          if(scenario==="withdraw")await unclaimed();
          const claim=JSON.parse((await post("streams/next",{},true,200)).body);assert.deepEqual(claim,c);
          const found=await post("streams/next",{ticket:c.ticket},true,200);
          assert.deepEqual(JSON.parse(found.body),c);
          for(const bad of [{ticket:b64(randomBytes(32))},{ticket:""},[c.ticket],{ticket:c.ticket,owner}]){
            const rejected=await post("streams/next",bad,true,403);
            assert(!rejected.body.includes(prompt));
          }
          const result=spawnSync(ui,["account::grants::tests::catalog_worker_decision","--exact","--ignored","--nocapture"],
            {encoding:"utf8",timeout:15000,env:{...process.env,DEVKEY_TEST_CATALOG_INBOX:JSON.stringify(claim),
              DEVKEY_TEST_GENERATION_LINK:locator,
              DEVKEY_TEST_CATALOG_DECISION:scenario==="deny"?"deny":"approve"}});
          assert.equal(result.status,0,"phone fixture failed");
          const decision=JSON.parse(result.stdout.match(/TEST_CATALOG_DECISION=(.+)/)[1]);
          const altered={...claim,generation:{...claim.generation,text:"NO"}};
          await post("streams/decide",{...decision,claim:altered},true,403);
          if(declared){
            for(const d of [undefined, {...details,title:"另一项任务"}, {...details,spend:{...details.spend,limitUsd:2}},
                            {...details,spend:{...details.spend,estimateUsd:0.01}}, {...details,spend:{...details.spend,services:["ark"]}}]){
              const changed={...claim,generation:{...generation,details:d}};
              await post("streams/decide",{...decision,claim:changed},true,403);
            }
          }
          await post("streams/decide",{...decision,approve:!decision.approve},true,403);
          const ack=JSON.parse((await post("streams/decide",decision,true,200)).body);
          if(scenario==="openai"){
            await summary(0);
            console.log("Verified scoped paid counts without opening review details.");
          }
          assert.equal(ack.state,scenario==="deny"?"denied":"approved");
          await post("streams/decide",decision,true,403);
          assert.equal((await db.prepare("SELECT details FROM review_requests").first()).details,null);
          await post(path,{...data,claim:altered},false,403);
          if(declared){
            await post(path,{...data,claim:{...claim,generation:{text:prompt,model,max_tokens:32}}},false,403);
          }
          await post(path,{...data,secret:b64(Buffer.alloc(32,23))},false,403);
          query={ticket:c.ticket,issued:c.issued,device:c.device,withdraw:false};
          const status=async (q)=>JSON.parse((await post("streams/status",q,true,200)).body);
          const initial=await status(query);
          assert.deepEqual(initial,{ticket:c.ticket,state:scenario==="deny"?"denied":"approved"});
          await post("streams/status",{...query,withdraw:true,device:b64(randomBytes(32))},true,403);
          await post("streams/status",{...query,withdraw:true,issued:c.issued-1},true,403);
          await post("streams/status",{...query,withdraw:true},false,403);
          if(scenario==="deny")await unclaimed();
          if(["openai","device","account","disable","logout","expired","withdraw","withdraw-race"].includes(scenario)){
            await unclaimed([c]);
          }
          if(scenario==="withdraw"||scenario==="withdraw-race"){
            const other=randomBytes(32),digest=hash("devkey.session.secret.v1\0",site,"\0",other);
            const msg=["devkey.session.v1",site,"login",pub,digest,timestamp].join("\n");
            await post("session",{timestamp,session_hash:digest,enroll:false,public_key:pub,signature:signature(msg)},false,200);
            await post("streams/status",{...query,withdraw:true},true,403,b64(other));
            await unclaimed([],other);
            const pressed=spawnSync(ui,["account::grants::tests::withdrawal_with_worker","--exact","--ignored","--nocapture"],
              {encoding:"utf8",timeout:15000,env:{...process.env,DEVKEY_TEST_CATALOG_INBOX:JSON.stringify(claim)}});
            assert.equal(pressed.status,0,"phone withdrawal fixture failed");
            const q=JSON.parse(pressed.stdout.match(/TEST_WITHDRAW=(.+)/)[1]);
            assert.deepEqual(q,{...query,withdraw:true});query=q;
            if(scenario==="withdraw"){
              const invalid={unclaimed_nonce:b64(randomBytes(32)),position:{direction:"first"}};
              await post("streams/next",invalid,false,403);
              for(const change of [{withdraw:true},{unclaimed_nonce:"bad"},{owner},{position:{direction:"before",issued:c.issued,device:c.device}}]){
                await post("streams/next",{...invalid,...change},true,403);
              }
              await recoverReceipt(query,async (path,request)=>JSON.parse((await post(path,request,true,200)).body),true);
              await unclaimed();
              assert.equal(calls,0);
              assert.deepEqual(await status(query),{ticket:c.ticket,state:"denied"});
            }
          }
          if(scenario==="device")assert.equal((await db.prepare(sql("revoke")).first()).device,c.device);
          if(scenario==="account")await db.prepare("UPDATE accounts SET disabled=1 WHERE id=?").bind(owner).run();
          if(scenario==="retire")assert.equal((await db.prepare(sql("retire-text",c.ticket)).first()).ticket,c.ticket);
          if(managePaid){
            // A paid-only site has no catalog management or registry secrets.
            const inspect={client_action:"inspect",device:c.device,nonce:b64(randomBytes(32))};
            await post("grants/clients",inspect,true,404);
            const before=JSON.parse((await post("streams/clients",inspect,true,200)).body);
            assert.equal(before.clients[0].text_access,"enabled");
            const {session_id,resource}=before,issued=Math.floor(Date.now()/1000)-1,nonce=b64(randomBytes(32));
            const message=["devkey.cloud.client.disable-paid-text.v1",site,owner,session_id,resource,c.device,nonce,issued].join("\n");
            const disable={client_action:"disable_text",owner,session_id,resource,device:c.device,nonce,issued,signature:signature(message)};
            const after=JSON.parse((await post("streams/clients",disable,true,200)).body);
            assert.deepEqual(after.clients,[{device:c.device,revoked:false,text_access:"disabled"}]);
            await post("streams/clients",disable,true,403);
          }else if(scenario==="disable")assert.equal((await db.prepare(sql("disable-text")).first()).device,c.device);
          if(scenario==="logout")await post("logout",{},true,200);
          if(scenario==="expired")await db.prepare("UPDATE review_requests SET approved_until=unixepoch()").run();
          if(["device","disable","expired"].includes(scenario))await unclaimed();
          if(["logout","account"].includes(scenario)){
            await post("streams/next",{unclaimed_nonce:b64(randomBytes(32)),position:{direction:"first"}},true,403);
          }
          if(scenario==="revoked")await kv.put("revoked",JSON.stringify({at:Date.now()-10,revoked:[gid]}));
          if(scenario==="live-block")assert.equal((await control("block",c.ticket)).ticket,c.ticket);
          if(scenario==="live-paused"){
            const paused=await control("pause");
            assert.equal(paused.enabled,0);assert(paused.resume_after>=paused.now+180);
            assert.equal(await control("resume",paused.version),null);
          }
          if(scenario==="live-midstream")await exerciseGateway(true);
          if(success&&scoped){
            // Same unspent ticket and matching prompt. Valid signature but
            // missing, reordered, added or duplicated authority must fail.
            const scope="devkey-reviewed-text-v1";
            for(const p of [[provider],[provider,"other"],[scope,provider],[provider,scope,scope],[provider,scope,"other"]]){
              await exerciseGateway(true,{p});
            }
            await exerciseGateway(true,{aud:[audience]});
            assert.equal(calls,0);
            assert.equal((await spent.prepare("SELECT count(*) AS n FROM review_spent").first()).n,0);
          }
          if(success)await exerciseGateway(false);
        }else{
          assert.equal(requests,3);
          if(scenario==="withdraw-race"){
            const [pickup,withdrawal]=await Promise.all([post(path,data,false),post("streams/status",query,true,200)]);
            reply=pickup;
            const ack=JSON.parse(withdrawal.body);
            assert.equal(ack.ticket,c.ticket);
            assert(["spent","withdrawn"].includes(ack.state));
            success=billed=ack.state==="spent";
            if(success)assert.equal(reply.status,200);
            else assert(reply.status===403||JSON.parse(reply.body).state==="denied");
            assert.equal(JSON.parse((await post("streams/status",query,true,200)).body).state,success?"spent":"denied");
          }else if(scenario==="race"){
            const replies=await Promise.all([post(path,data,false),post(path,data,false)]);
            assert.deepEqual(replies.map(r=>r.status).sort(),[200,403]);reply=replies.find(r=>r.status===200);
          }else reply=await post(path,data,false,success||["deny","retire","withdraw"].includes(scenario)?200:403);
          if(success||!["deny","retire","withdraw","withdraw-race"].includes(scenario))await post(path,data,false,403);
          if(["openai","withdraw-race"].includes(scenario))await unclaimed();
          if(success){
            await exerciseGateway(true);
            assert.deepEqual(JSON.parse((await post("streams/status",{...query,withdraw:true},true,200)).body),{ticket:c.ticket,state:"spent"});
          }
          else assertDenied(reply,c.ticket);
        }
        res.writeHead(reply.status,{"content-type":"application/json","content-length":Buffer.byteLength(reply.body)});
        res.end(reply.body);
      }catch(e){problem=e;res.writeHead(500);res.end()}
    });
    try{
      db=await runtime.getD1Database("DB","account");
      const migrations=readdirSync(resolve(accounts,"migrations")).sort().map(name=>resolve(accounts,"migrations",name));
      for(const file of [...migrations,resolve(__dirname,"../../cloud/review-schema.sql")]){
        const sql=readFileSync(file,"utf8").replace(/^--.*$/gm,"");
        for(const statement of sql.trim().split(/\n(?=CREATE )/))await db.prepare(statement).run();
      }
      if(budget){
        const ddl=execFileSync(cli,["budget-schema","100","150","300"],{encoding:"utf8"});
        for(const statement of ddl.trim().split(/\n(?=CREATE |INSERT )/))await db.prepare(statement).run();
      }
      if(finance)await finance.install(db);
      spent=await runtime.getD1Database("REVIEW_SPENT","gateway");
      for(const statement of readFileSync(resolve(edge,"review-spent.sql"),"utf8").replace(/^--.*$/gm,"").trim().split(/\n(?=CREATE )/)){
        await spent.prepare(statement).run();
      }
      if(useKV){
        kv=await runtime.getKVNamespace("REVOCATIONS","gateway");
        await kv.put("revoked",JSON.stringify({at:Date.now()-50,revoked:[]}));
      }
      if(live&&scenario!=="live-empty"){
        const initial=await control("init");
        assert.equal(initial.enabled,0);
        const active=await control("resume",initial.version);
        assert.equal(active.enabled,1);assert.notEqual(active.version,initial.version);
        assert.equal(await control("resume",initial.version),null);
        if(scenario==="live-missing")await spent.prepare("DROP TABLE review_blocks").run();
        if(scenario==="live-wrong-model")await spent.prepare("UPDATE review_control SET model='other'").run();
        if(scenario==="live-future")await spent.prepare("UPDATE review_control SET since=unixepoch()+120").run();
        if(scenario==="live-openai"){
          const other=b64(randomBytes(32));assert.equal((await control("block",other)).ticket,other);
          await spent.prepare("INSERT INTO review_blocks VALUES(?,unixepoch()-1)").bind(b64(randomBytes(32))).run();
          const cron=await runtime.getWorker("gateway");
          await cron.scheduled({cron:"* * * * *",scheduledTime:Date.now()+86400000});
          assert.equal((await control("status")).blocks,1);
          assert.equal((await spent.prepare("SELECT ticket FROM review_blocks").first()).ticket,other);
        }
      }
      const login=signature(["devkey.session.v1",site,"enroll",pub,session_hash,timestamp].join("\n"));
      await post("session",{timestamp,session_hash,enroll:true,public_key:pub,signature:login},false,200);
      if(scenario==="disable"&&!managePaid)await post("streams/clients",{client_action:"list",after:"",nonce:b64(randomBytes(32))},true,404);
      server.listen(0,"127.0.0.1");await once(server,"listening");
      const child=spawn(test,["read::tests::grant_client_with_packaged_workers","--exact","--ignored","--nocapture"],{
        env:{...process.env,DEVKEY_GRANT_TEST_CASE:"paid-"+(budget?"budget-":"")+scenario,DEVKEY_GRANT_TEST_ENDPOINT:"127.0.0.1:"+server.address().port,
          DEVKEY_GRANT_TEST_PROFILE:JSON.stringify({site,owner,target})},timeout:60000});
      let output="";
      for(const stream of [child.stdout,child.stderr])stream.on("data",chunk=>output+=chunk);
      const [exitCode]=await once(child,"close");
      if(problem)throw problem;
      assert.equal(exitCode,0,"Rust transport failed "+scenario+" after "+requests);
      assert.equal(output.includes("TEST_PAID_LOCATOR="+locator),!early);
      if(declared&&success)console.log("Verified signed paid declaration and provider payload isolation.");
      if(!early && !finance && scenario==="deny")console.log("Verified paid QR lookup through Native Shell and both decision paths with local D1.");
      if(scenario==="withdraw-race")assert.equal(output.includes("Withdrawal won."),!success);
      assert.equal(requests,early?1:3);assert.equal(calls,Number(billed),scenario);
      assert.equal((await spent.prepare("SELECT count(*) AS n FROM review_spent").first()).n,Number(billed));
      assert(output.includes("Verified reviewed client."));if(!early)assert(output.includes("核对码 "+code));
      assert(!output.includes(prompt)&&!output.includes("sk1.")&&!output.includes("only_synthetic_secret")&&!output.includes(secret));
      if(finance){
        const stats=execFileSync(cli,["finance-status"],{encoding:"utf8"});
        const balance=await db.prepare(stats).first();
        if(scenario==="expired")assert.equal(balance,null);
        else assert.equal(balance.reserved_cents,billed?150:0);
        if(scenario==="xai")console.log("Verified member consent and private owner signoff with two Native Shell sessions and D1.");
      }else if(budget){
        const stats=execFileSync(cli,["budget-status"],{encoding:"utf8"});
        const reserved=["xai","truncated","revoked"].includes(scenario)?150:0;
        const balance=await db.prepare(stats).first();
        assert.equal(balance.reserved_cents,reserved);
        assert.equal(balance.reservations,Number(reserved>0));
        if(scenario==="xai"){
          await require("./budget.cjs")({db,stats,post,b64,hash,site,owner,target,session_hash,
            generation,audience,wire,signature,cli,calls:()=>calls});
        }
      }
      const inspect=async (role,db,valid,restored=false)=>{
        const sql=execFileSync(cli,["cleanup-query",role],{encoding:"utf8",timeout:5000}).trim();
        const result=await db.prepare(sql).all();
        const checked=spawnSync(cli,["check-cleanup",role,...(restored?["--restored"]:[])],
          {input:JSON.stringify([result]),encoding:"utf8",timeout:5000});
        assert.equal(checked.status,valid?0:1,"review snapshot "+role);
        assert.equal(Boolean(checked.stdout),valid);
        assert(!checked.stdout.includes(owner)&&!checked.stderr.includes(prompt));
      };
      await inspect("account",db,true);
      await inspect("gateway",spent,true);
      if(scenario==="off"||scenario==="openai"||scenario==="no-cleanup"){
        // Use D1 time rather than the caller's scheduledTime. An active spent
        // ticket must outlive a sweep even if the trigger is a day ahead.
        await db.prepare("INSERT INTO devices(owner,device,public_key) VALUES(?,?,?)").bind(owner,"stale","test").run();
        await db.prepare("INSERT INTO review_access VALUES(?,?,1)").bind(owner,"stale").run();
        await db.prepare("INSERT INTO review_requests(owner,device,ticket,resource,issued,expires,state,details) VALUES(?,?,?, ?,unixepoch()-181,unixepoch()-1,'pending','expired')")
          .bind(owner,"stale",b64(randomBytes(32)),b64(randomBytes(32))).run();
        await spent.prepare("INSERT INTO review_spent VALUES(?,unixepoch()-1)").bind(b64(randomBytes(32))).run();
        await inspect("account",db,false);
        await inspect("gateway",spent,false,true);
        const count=async db=>(await db.prepare("SELECT count(*) AS n FROM "+(db===spent?"review_spent":"review_requests")).first()).n;
        const before=scenario==="openai"?2:1;
        for(const name of ["account","gateway"]){
          const w=await runtime.getWorker(name),table=name==="account"?db:spent;
          await w.scheduled({cron:"0 * * * *",scheduledTime:Date.now()});
          assert.equal(await count(table),before);
          for(let i=0;i<2;i++){
            await w.scheduled({cron:"* * * * *",scheduledTime:Date.now()+86400000});
            const disabled=name==="account"&&scenario==="no-cleanup";
            assert.equal(await count(table),before-Number(!disabled),name+" sweep");
          }
        }
        assert.equal((await db.prepare("SELECT enabled FROM review_access WHERE device='stale'").first()).enabled,1);
        await inspect("account",db,scenario!=="no-cleanup");
        await inspect("account",db,false,true);
        await inspect("gateway",spent,scenario!=="openai",true);
        if(scenario==="off"){
          await db.prepare("UPDATE review_access SET enabled=0").run();
          await inspect("account",db,true,true);
          await spent.prepare("INSERT INTO review_spent VALUES(?,unixepoch()-121)").bind(b64(randomBytes(32))).run();
          await inspect("gateway",spent,false);
          // 501 expired tickets plus the overdue ticket. Never drop the
          // entire queue in one invocation, even with a day-ahead trigger.
          await spent.prepare("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<501) INSERT INTO review_spent SELECT printf('%043d',i),unixepoch()-121 FROM n").run();
          const cron=await runtime.getWorker("gateway");
          await cron.scheduled({cron:"* * * * *",scheduledTime:Date.now()+86400000});
          assert.equal(await count(spent),2);
          await cron.scheduled({cron:"* * * * *",scheduledTime:Date.now()});
          assert.equal(await count(spent),0);
          await db.prepare("DROP INDEX review_requests_expiry").run();
          await inspect("account",db,false);
          console.log("Verified aggregate cleanup checks, overdue data, missing index and isolated recovery.");
        }
        console.log("Verified expiry sweep: "+scenario);
      }
      console.log("Verified one-shot review: "+testCase);
    }finally{server.close();await runtime.dispose()}
  }
};
