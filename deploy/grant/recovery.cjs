// Each submission and pickup is a separate Rust process. The normal binary
// checks the journal offline. Only the test build accepts loopback HTTP.
const assert=require("node:assert/strict");
const {spawn,spawnSync}=require("node:child_process");
const {once}=require("node:events");
const {mkdtempSync,chmodSync,renameSync,writeFileSync,readFileSync,readdirSync,rmSync,realpathSync}=require("node:fs");
const {tmpdir}=require("node:os");
const {join}=require("node:path");

module.exports=async({scenario,server,cli,wag,profile,compile,sequence,state,onLink,codex})=>{
  const binary=compile(".",["test","--no-run"]);
  const dir=mkdtempSync(join(realpathSync(tmpdir()),"devkey-grant-test-"));
  const observe=["recover-normal","recover-ack","recover-deny"].includes(scenario);
  let pin,keys;
  const client=(name,...args)=>spawnSync(cli,[name,dir,...args],{encoding:"utf8",timeout:4000});
  const status=()=>{
    const p=keys ? client("cloud-client",pin,"--key-dir",keys,"status") : client("status");
    if(keys) assert.equal(client("cloud-client",pin,"status").status,1);
    else assert.deepEqual(client("cloud-client",pin,"status").stdout,p.stdout);
    assert.equal(p.status,0);assert.equal(p.stderr,"");
    const info=JSON.parse(p.stdout);
    assert.equal(info.localOnly,true);
    assert(!p.stdout.includes("sk1.")&&!p.stdout.includes(profile.owner));
    if(info.grantId){
      const args=keys ? ["--key-dir",keys] : [];
      const before=readFileSync(join(dir,"catalog-request.json"));
      // Use the original request ID observed by the isolated issuer.
      // A fresh default connection has no permission to submit or redeem.
      const outcomeId=state().gid;
      assert.equal(outcomeId,info.grantId);
      const snapshot=[...sequence];
      const expected={
        localOnly:true,remoteChecked:false,identityMatched:true,requestMatched:true,
        state:info.state,deadline:info.deadline,expired:info.expired,
        pickupEvidence:({reading:"verified",read:"verified",denied:"denied"})[info.state]||"unconfirmed",
        modelListEvidence:({reading:"uncertain",read:"verified"})[info.state]||"notRecorded",
        deliveryConfirmed:false,retryAuthorized:false
      };
      const report=client("cloud-client",pin,...args,"check-outcome",outcomeId);
      assert.equal(report.status,0);
      assert.deepEqual(JSON.parse(report.stdout),expected);
      const frames=[
        {id:1,method:"initialize",params:{protocolVersion:"2025-11-25"}},
        {method:"notifications/initialized"},
        {id:2,method:"tools/call",params:{name:"get_status",arguments:{outcomeId}}}
      ];
      const fresh=spawnSync(cli,["cloud-client",dir,pin,...args,"mcp"],{
        encoding:"utf8",timeout:4000,
        input:frames.map(frame=>JSON.stringify({jsonrpc:"2.0",...frame})).join("\n")+"\n"
      });
      assert.equal(fresh.status,0);
      assert.equal(fresh.stderr,"");
      const reply=JSON.parse(fresh.stdout.trim().split("\n").at(-1)).result;
      assert.equal(reply.isError,false);
      assert.deepEqual(reply.structuredContent,expected);
      assert.deepEqual(JSON.parse(reply.content[0].text),expected);
      assert.deepEqual(sequence,snapshot);
      const check=client("cloud-client",pin,...args,"check-resume",info.grantId);
      assert.equal(check.status,info.canWait?0:1);
      if(info.canWait){
        assert.equal(check.stderr,"");
        assert.deepEqual(JSON.parse(check.stdout),{
          localOnly:true,identityMatched:true,requestMatched:true,state:info.state,
          deadline:info.deadline,canWait:true,enrollmentChecked:false,permissionChecked:false
        });
      }else assert.equal(check.stdout,"");
      const lookup=client("cloud-client",pin,...args,"review-link",info.grantId);
      if(["submitted","waiting"].includes(info.state)&&!info.expired){
        assert.equal(lookup.status,0);
        assert.equal(lookup.stderr,"");
        assert.match(lookup.stdout,/^devkey-pair:\/\/catalog\/v1\/[0-9]+(\/[a-zA-Z0-9_-]{43}){3}\n$/);
        assert(!lookup.stdout.includes(profile.site)&&!lookup.stdout.includes(profile.owner));
        if(!keys)assert.deepEqual(client("review-link",info.grantId).stdout,lookup.stdout);
        const piped=client("cloud-client",pin,...args,"review-link",info.grantId,"--qr");
        assert.equal(piped.status,1);assert.equal(piped.stdout,"");
        if(scenario==="recover-normal"||scenario==="recover-deny")onLink(lookup.stdout.trim());
      }else{
        assert.equal(lookup.status,1);assert.equal(lookup.stdout,"");
      }
      assert.deepEqual(readFileSync(join(dir,"catalog-request.json")),before);
    }
    return info;
  };
  async function step(action,id=""){
    const child=spawn(binary,["read::tests::grant_client_with_packaged_workers","--exact","--ignored","--nocapture"],{
      timeout:30000,env:{...process.env,DEVKEY_GRANT_TEST_PROFILE:JSON.stringify(profile),
        DEVKEY_GRANT_TEST_PIN:pin,DEVKEY_GRANT_TEST_STEP:action,DEVKEY_GRANT_TEST_ID:id,DEVKEY_GRANT_TEST_CASE:scenario,
        DEVKEY_GRANT_TEST_DIR:dir,DEVKEY_GRANT_TEST_ENDPOINT:"127.0.0.1:"+server.address().port}});
    let output="";
    for(const stream of [child.stdout,child.stderr])stream.on("data",chunk=>output+=chunk);
    const [exit]=await once(child,"close");
    assert.equal(exit,0,scenario+" "+action+" failed after "+sequence.join(","));
    assert(output.includes("Verified recovery step.")&&!output.includes("sk1.")&&!output.includes("only_synthetic_secret"));
    if(action==="watch")assert(output.includes("Verified remote receipt without pickup."));
    if(action==="request"&&scenario==="recover-normal"){
      const marker="Verified pinned gateway-only MCP against packaged Worker.";
      assert(output.includes(marker));
      console.log(marker);
    }
    if(action==="request"&&observe)
      assert(output.includes("Verified MCP submission and replay refusal."));
    if(action==="wait")assert(output.includes("核对码 "+state().code));
  }
  try{
    writeFileSync(join(dir,"client.key"),Buffer.alloc(32,9),{mode:0o600});
    writeFileSync(join(dir,"client.json"),JSON.stringify(profile),{mode:0o600});
    const {owner,...route}=profile;
    const {device}=JSON.parse(client("public").stdout);
    const pinResult=spawnSync(cli,["cloud-pin",owner,device],{input:JSON.stringify(route),encoding:"utf8",timeout:4000});
    assert.equal(pinResult.status,0);
    pin=pinResult.stdout.trim();
    assert.equal(JSON.parse(client("cloud-client",pin,"check").stdout).identityMatched,true);
    assert.equal(status().state,"empty");
    if(scenario.startsWith("recover-mcp-")){
      if(wag){
        const file=join(dir,"workload.jwt");
        const reject=()=>{
          for(const action of ["check-wag","request-wag","check-oauth","request-oauth"]){
            const bad=client("cloud-client",pin,action);
            assert.equal(bad.status,1);
            assert(!bad.stdout&&!bad.stderr.includes(wag.assertion));
          }
          assert.equal(status().state,"empty");
        };
        reject();
        writeFileSync(file,"invalid",{mode:0o400});
        reject();
        chmodSync(file,0o600);
        writeFileSync(file,wag.assertion+"\n");
        reject();
        chmodSync(file,0o400);
        const report=client("cloud-client",pin,wag.exchange?"check-oauth":"check-wag");
        assert.equal(client("cloud-client",pin,wag.exchange?"check-wag":"check-oauth").status,1);
        assert.deepEqual(JSON.parse(report.stdout),{localOnly:true,destinationMatched:true,timeValid:true,
          signatureChecked:false,permissionChecked:false});
        assert(!report.stderr);
        assert.equal(status().state,"empty");
      }
      if(wag||scenario==="recover-mcp-read"||scenario==="recover-mcp-withdraw"){
        keys=mkdtempSync(join(realpathSync(tmpdir()),"devkey-grant-test-keys-"));
        renameSync(join(dir,"client.key"),join(keys,"client.key"));
        chmodSync(join(keys,"client.key"),0o400);
        chmodSync(keys,0o500);
        assert.equal(status().state,"empty");
      }
      const verifyLookup=async(tool,receipt)=>{
        const {grantId,checkCode,deadline,environment,audience}=receipt;
        assert(!receipt.review && !JSON.stringify(receipt).includes("devkey-pair:"));
        const snapshot=()=>readFileSync(join(dir,"catalog-request.json"));
        const before=snapshot();
        const calls=[...sequence];
        const remote=state().calls;
        const params={reviewId:grantId};
        await tool("get_status",{resumeId:grantId,reviewId:grantId},true);
        assert.deepEqual(await tool("get_status",{resumeId:grantId}),{
          localOnly:true,identityMatched:true,requestMatched:true,state:receipt.state,
          deadline,canWait:true,enrollmentChecked:false,permissionChecked:false
        });
        await tool("get_status",{reviewId:grantId+"x"},true);
        await tool("get_status",{...params,site:profile.site},true);
        const result=await tool("get_status",params);
        const args=keys?["--key-dir",keys]:[];
        const local=client("cloud-client",pin,...args,"review-link",grantId);
        assert.equal(local.status,0);
        assert.deepEqual(result,{localOnly:true,remoteChecked:false,scope:"cloudCatalog",
          site:profile.site,environment,provider:profile.target.provider,audience,
          review:{id:grantId,checkCode,deadline,url:local.stdout.trim()}});
        assert.deepEqual(await tool("get_status",params),result);
        assert.deepEqual(await tool("get_status"),receipt);
        assert.deepEqual(snapshot(),before);
        assert.deepEqual(sequence,calls);
        assert.equal(state().calls,remote);
        onLink(result.review.url);
      };
      await require("./mcp-read.cjs")({dir,keys,pin,profile,scenario,server,binary,state,status,sequence,wag,verifyLookup,codex});
      if(wag)assert(!readFileSync(join(dir,"catalog-request.json"),"utf8").includes("dkw1."));
      if(wag)assert(!readFileSync(join(dir,"catalog-request.json"),"utf8").includes(wag.assertion));
      return;
    }
    await step(scenario==="recover-pending"?"read":"request");
    const pending=status();
    assert.equal(pending.grantId,state().gid);
    assert.equal(pending.state,scenario==="recover-ack"?"unconfirmed":scenario==="recover-pending"?"waiting":"submitted");
    assert.equal(pending.deadline-pending.issued,180);
    assert(pending.canWait&&!pending.expired);
    const record=()=>readFileSync(join(dir,"catalog-request.json"),"utf8");
    const before=record();
    const {createHash,createHmac}=require("node:crypto");
    const recordData=JSON.parse(before);
    assert.deepEqual(Object.keys(recordData).sort(),["issued","nonce","stage","tag"]);
    const resource=JSON.parse(client("inspect").stdout).resource;
    assert.equal(JSON.parse(client("public").stdout).device,device);
    function mac(domain){
      return createHmac("sha256",Buffer.alloc(32,9)).update(
        [domain,profile.site,profile.owner,device,resource,recordData.issued,recordData.nonce,""].join("\0"));
    }
    const pickup=mac("devkey.catalog.pickup.v1").digest("base64url");
    const expected=createHash("sha256").update(["devkey.cloud.pickup.v1",profile.site,pickup].join("\0")).digest("base64url");
    assert.equal(pending.grantId,"cg-"+expected);
    assert.equal(recordData.tag,mac("devkey.catalog.record.v1").update(JSON.stringify(recordData.stage)).digest("base64url"));
    assert(!before.includes(pickup));
    assert.deepEqual(readdirSync(dir).sort(),["catalog-request.json","client.json","client.key"]);
    for(const [action,...args] of [["request"],["read"],["wait","cg-"+"A".repeat(43)]]){
      const bad=client(action,...args);
      assert.equal(bad.status,1);
      assert.equal(bad.stdout,"");assert.equal(record(),before);
    }
    if(observe){
      await step("watch",pending.grantId);
      assert.equal(record(),before);
      assert.deepEqual(status(),pending);
      assert.deepEqual(sequence,["health","request","watch","watch"]);
      assert.equal(state().calls,0);
    }
    await step("wait",pending.grantId);
    const after=status();
    assert.equal(after.grantId,pending.grantId);
    assert.equal(after.checkCode,state().code);
    assert.equal(after.deadline,pending.deadline);
    const lost=scenario==="recover-token",denied=scenario==="recover-deny";
    const forwarded=!lost&&!denied;
    assert.equal(after.state,lost?"waiting":denied?"denied":scenario==="recover-read"?"reading":"read");
    if(lost){
      await step("wait",pending.grantId);
      assert.deepEqual(status(),after);
    }else{
      assert(!after.canWait);
      assert.equal(client("wait",pending.grantId).status,1);
    }
    assert.deepEqual(sequence,["health","request",...(observe?["watch","watch"]:["collect"]),"collect",...(forwarded?["read"]:lost?["collect"]:[])]);
    assert.equal(state().failed,false);
    assert.equal(state().deniedAfterRevocation,forwarded);
    assert.equal(state().calls,Number(forwarded));
    assert(!record().includes("sample-v1")&&!record().includes("sk1."));
  }finally{
    if(keys){chmodSync(keys,0o700);rmSync(keys,{recursive:true,force:true});}
    rmSync(dir,{recursive:true,force:true});
  }
};
