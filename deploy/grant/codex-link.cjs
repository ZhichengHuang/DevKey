// Optional isolated test. The only MCP endpoint is the fixture's loopback
// listener. No model turns, user configuration, external issuer or provider.
const assert = require("node:assert/strict");
const {spawn} = require("node:child_process");
const {mkdtempSync, mkdirSync, writeFileSync} = require("node:fs");
const {rm} = require("node:fs/promises");
const {tmpdir} = require("node:os");
const {join} = require("node:path");
const {once} = require("node:events");
const {createInterface} = require("node:readline");

module.exports = async ({token, port, profile, pin, wag, state, status, sequence, verifyLookup}) => {
  assert.match(port, /^[0-9]{1,5}$/);
  const home = mkdtempSync(join(tmpdir(),"devkey-link-"));
  const config = join(home,"codex");
  const server = "devkey_cloud";
  let child, closed;
  try {
    mkdirSync(config,{mode:0o700});
    writeFileSync(join(config,"config.toml"), `model_provider = "devkey-test"
[model_providers.devkey-test]
name = "No model requests"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
supports_websockets = false
[mcp_servers.devkey_cloud]
url = "http://127.0.0.1:${port}/mcp"
bearer_token_env_var = "DEVKEY_TEST_MCP_TOKEN"
`,{mode:0o600});
    child = spawn("codex",["app-server","--stdio"],{
      cwd:home, timeout:24000, stdio:["pipe","pipe","ignore"],
      env:{HOME:home,CODEX_HOME:config,PATH:process.env.PATH,NO_COLOR:"1",DEVKEY_TEST_MCP_TOKEN:token}
    });
    closed = once(child,"close");
    const lines = createInterface({input:child.stdout})[Symbol.asyncIterator]();
    let serial=0;
    async function rpc(method,params,notify=false) {
      const id = notify ? undefined : ++serial;
      child.stdin.write(JSON.stringify({method,id,params})+"\n");
      if(notify)return;
      for(;;){
        const frame=await lines.next();
        assert(!frame.done,"Codex stopped before replying");
        const packet=JSON.parse(frame.value);
        if(packet.id!==id||packet.method)continue;
        for(const denied of [token,pin,profile.owner,wag.assertion,"workload.jwt","client.key","sk1.","dkw1."])
          assert(!frame.value.includes(denied),"Unexpected private field");
        assert(!packet.error,"Codex RPC failed at "+method);
        return packet.result;
      }
    }
    await rpc("initialize",{clientInfo:{name:"devkey_test",version:"0.1.0"},capabilities:{experimentalApi:true}});
    await rpc("initialized",{},true);
    const list=await rpc("mcpServerStatus/list",{serverName:server,detail:"toolsAndAuthOnly"});
    const tools=list.data.find(s=>s.name===server)?.tools;
    assert(tools?.get_status?.inputSchema?.properties?.reviewId);
    assert(tools.get_status.inputSchema.properties.resumeId);
    assert.equal(tools.wait_for_approval.inputSchema.properties.maxChecks.maximum,4);
    const {thread}=await rpc("thread/start",{ephemeral:true,cwd:home,sandbox:"read-only",approvalPolicy:"never"});
    async function tool(tool,args={},fail=false){
      const r=await rpc("mcpServer/tool/call",{threadId:thread.id,server,tool,arguments:args});
      assert.equal(Boolean(r.isError),fail,tool);
      if(fail){
        assert(!JSON.stringify(r).includes("devkey-pair:"));
        return;
      }
      return JSON.parse(r.content[0].text);
    }
    const {environment,provider}=await tool("get_deployment");
    const caps=await tool("list_capabilities");
    assert(caps.catalogReviewLinkEnabled&&caps.watchEnabled&&!caps.collect);
    const {requestGuard}=await tool("get_status");
    const receipt=await tool("request_grant",{environment,provider,requestGuard});
    const {grantId}=receipt;
    assert.equal(grantId,state().gid);
    assert.deepEqual(receipt,status());
    await verifyLookup(tool,receipt);
    const before=[...sequence];
    await tool("get_status",{outcomeId:"cg-"+profile.owner},true);
    assert.deepEqual(await tool("get_status",{outcomeId:grantId}),{
      localOnly:true,remoteChecked:false,identityMatched:true,requestMatched:true,
      state:"submitted",deadline:receipt.deadline,expired:false,pickupEvidence:"unconfirmed",
      modelListEvidence:"notRecorded",deliveryConfirmed:false,retryAuthorized:false
    });
    assert.deepEqual(await tool("get_status",{resumeId:grantId}),{
      localOnly:true,identityMatched:true,requestMatched:true,state:receipt.state,
      deadline:receipt.deadline,canWait:true,enrollmentChecked:false,permissionChecked:false
    });
    assert.deepEqual(sequence,before);
    const pending=await tool("wait_for_approval",{grantId,maxChecks:1});
    assert.equal(pending.remoteState,"pending");
    assert(!pending.readGuard&&!pending.readPerformed);
    assert.deepEqual(sequence,["health","request","watch"]);
    const decision=await tool("wait_for_approval",{grantId,maxChecks:1});
    assert.equal(decision.remoteState,"approved");
    assert(!decision.readGuard&&!decision.readPerformed);
    await tool("get_status",{reviewId:grantId},true);
    assert.equal(state().calls,0);
    assert.deepEqual(sequence,["health","request","watch","watch"]);
    console.log("Verified Codex offline receipt match and separate pending and approved checks without pickup.");
  } finally {
    try {
      if(child){
        // Allow app-server to finish its background writes on EOF.
        const stop = setTimeout(()=>child.kill(),2000);
        try {
          child.stdin.end();
          await closed;
        } finally {
          clearTimeout(stop);
        }
      }
    } finally {
      // A helper can still finish a file after the parent closes. Retry
      // transient filesystem races only, and fail if cleanup cannot finish.
      await rm(home,{recursive:true,force:true,maxRetries:5,retryDelay:100});
    }
  }
};
