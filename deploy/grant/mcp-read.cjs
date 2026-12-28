// Send actual JSON-RPC frames to a single Rust test process. Its transport
// reaches only local unpacked Workers; test output must never contain tokens.
const assert=require("node:assert/strict");
const {spawn}=require("node:child_process");
const {once}=require("node:events");
const {createInterface}=require("node:readline");

module.exports=async({dir,keys,wag,pin,profile,scenario,server,binary,state,status,sequence,verifyLookup,codex})=>{
  const child=spawn(binary,["read::tests::grant_client_with_packaged_workers","--exact","--ignored","--nocapture"],{
    timeout:30000,env:{...process.env,DEVKEY_GRANT_TEST_PROFILE:JSON.stringify(profile),
      DEVKEY_GRANT_TEST_PIN:pin,DEVKEY_GRANT_TEST_STEP:"mcp",DEVKEY_GRANT_TEST_CASE:scenario,
      DEVKEY_GRANT_TEST_KEYS:keys||"",DEVKEY_GRANT_TEST_DIR:dir,DEVKEY_GRANT_TEST_ENDPOINT:"127.0.0.1:"+server.address().port}});
  const closed=once(child,"close");
  let errors="";
  child.stderr.on("data",c=>errors+=c);
  if(scenario==="recover-mcp-http"){
    try{
      await require("./mcp-http.cjs")({child,profile,pin,wag,state,status,sequence,verifyLookup,codex});
    }finally{
      child.kill();
      const [,signal]=await closed;
      assert.equal(signal,"SIGTERM");
      assert(!errors.includes(profile.owner)&&!errors.includes("dkw1.")&&!errors.includes("sk1."));
    }
    return;
  }
  const lines=createInterface({input:child.stdout})[Symbol.asyncIterator]();
  let serial=0;
  async function rpc(method,params,notify=false){
    const id=notify?undefined:++serial;
    child.stdin.write(JSON.stringify({jsonrpc:"2.0",id,method,params})+"\n");
    if(notify)return;
    for(;;){
      const frame=await lines.next();
      assert(!frame.done,"MCP session ended early");
      const line=frame.value;
      if(!line.startsWith("{"))continue;
      for(const denied of ["dkw1.","sk1.",profile.owner,pin,"client.key","only_synthetic_secret","public_key","signature"])
        assert(!line.includes(denied),"unexpected private data in MCP reply");
      if(wag)assert(!line.includes(wag.assertion)&&!line.includes("workload.jwt"));
      const msg=JSON.parse(line);
      assert.equal(msg.id,id);
      assert.equal(msg.jsonrpc,"2.0");
      assert(!msg.error);
      return msg.result;
    }
  }
  async function tool(name,args={},fail=false){
    const r=await rpc("tools/call",{name,arguments:args});
    assert.equal(r.isError,fail,name+" "+scenario);
    if(fail){assert(!r.structuredContent);return;}
    assert.deepEqual(JSON.parse(r.content[0].text),r.structuredContent);
    return r.structuredContent;
  }
  try{
    await rpc("initialize",{protocolVersion:"2025-06-18",capabilities:{},clientInfo:{name:"isolated",version:"1"}});
    await rpc("notifications/initialized",{},true);
    assert.equal((await tool("list_capabilities")).separateKeyDirectory,Boolean(keys));
    assert.equal((await tool("list_capabilities")).workloadAssertionRequired,Boolean(wag));
    assert.equal((await tool("list_capabilities")).oauthExchange,Boolean(wag?.exchange));
    const {environment,provider}=await tool("get_deployment");
    const {requestGuard}=await tool("get_status");
    const receipt=await tool("request_grant",{environment,provider,requestGuard});
    const {grantId}=receipt;
    assert.equal(grantId,state().gid);
    assert.deepEqual(receipt,status());
    await verifyLookup(tool,receipt);
    const approval=await tool("wait_for_approval",{grantId});
    await tool("get_status",{reviewId:grantId},true);
    assert.equal(state().calls,0);
    assert.equal(approval.remoteState,scenario==="recover-mcp-denied"?"denied":"approved");
    assert.equal(approval.readPerformed,false);
    assert.deepEqual(sequence,["health","request","watch","watch"]);
    const approved=approval.remoteState==="approved";
    assert.equal(typeof approval.readGuard,approved?"string":"undefined");
    // The offline view cannot claim a remote approval, or consume the
    // original channel's one-use read guard.
    const local=await tool("get_status",{outcomeId:grantId});
    assert.equal(local.state,"submitted");
    assert.equal(local.pickupEvidence,"unconfirmed");
    assert.equal(local.modelListEvidence,"notRecorded");
    assert.equal(local.retryAuthorized,false);
    assert(!local.readGuard&&!local.requestGuard&&!local.review);
    const args={grantId,readGuard:approval.readGuard||requestGuard};
    const swapped=scenario==="recover-mcp-swap";
    const success=scenario==="recover-mcp-read"||Boolean(wag);
    const read=await tool("read_approved_models",swapped?{...args,grantId:grantId+"a"}:args,!success);
    if(success){
      const models=Array.from({length:50},(_,i)=>"sample-v"+(100+i));
      assert.deepEqual(read,{grantId,provider,models,modelsInPage:55,truncated:true,readPerformed:true});
    }
    await tool("read_approved_models",args,true);
    const after=status();
    assert.deepEqual(await tool("get_status"),after);
    const fetched=success||scenario==="recover-mcp-drop";
    const collected=approved&&!swapped;
    assert.deepEqual(sequence,["health","request","watch","watch",...(collected?["collect"]:[]),...(fetched?["read"]:[])]);
    assert.equal(after.state,({"recover-mcp-oauth":"read","recover-mcp-read":"read","recover-mcp-wag":"read","recover-mcp-lost":"waiting",
      "recover-mcp-drop":"reading","recover-mcp-withdraw":"denied"})[scenario]||"submitted");
    assert.equal(state().failed,false);
    assert.equal(state().calls,Number(fetched));
    assert.equal(state().deniedAfterRevocation,fetched);
  }finally{
    child.stdin.end();
    const [code]=await closed;
    assert.equal(code,0);
    assert(!errors.includes(profile.owner)&&!errors.includes("dkw1.")&&!errors.includes("sk1.")&&!errors.includes("only_synthetic_secret"));
  }
};
