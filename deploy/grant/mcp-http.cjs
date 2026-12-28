// Exercise the real HTTP listener with an isolated Worker transport. The test
// bearer only travels on stdin and loopback. Never print a response or token.
const assert=require("node:assert/strict");
const {randomBytes}=require("node:crypto");
const {request}=require("node:http");
const {createInterface}=require("node:readline");

module.exports=async({child,profile,pin,wag,state,status,sequence,verifyLookup,codex})=>{
  const token=randomBytes(32).toString("hex");
  const log=createInterface({input:child.stderr})[Symbol.asyncIterator]();
  child.stdin.end(token+"\n");
  const line=(await log.next()).value;
  const found=/^DevKey MCP listening on http:\/\/127\.0\.0\.1:(\d+)\/mcp$/.exec(line);
  assert(found,"No loopback listener");
  if(codex) return require("./codex-link.cjs")({
    token,port:found[1],profile,pin,wag,state,status,sequence,verifyLookup
  });
  let id=0,sid;
  async function rpc(method,params,notify=false){
    const body=JSON.stringify({jsonrpc:"2.0",id:notify?undefined:++id,method,params});
    const headers={"content-type":"application/json",accept:"application/json, text/event-stream",
      "content-length":Buffer.byteLength(body),authorization:"Bearer "+token};
    if(sid)headers["mcp-session-id"]=sid;
    const reply=await new Promise((resolve,reject)=>{
      request({hostname:"127.0.0.1",port:Number(found[1]),path:"/mcp",method:"POST",headers,agent:false},
        resolve).on("error",reject).end(body);
    });
    let raw="";
    for await(const chunk of reply)raw+=chunk;
    assert.equal(reply.statusCode,notify?202:200);
    assert.equal(reply.headers["cache-control"],"no-store");
    if(notify){assert(!raw);return;}
    if(!sid)sid=reply.headers["mcp-session-id"];
    assert(sid&&sid.length===43);
    for(const denied of [token,sid,wag.assertion,profile.owner,pin,"dkw1.","sk1.","workload.jwt",
      "client.key","public_key","signature"])assert(!raw.includes(denied),"Unexpected private data");
    const frame=JSON.parse(raw);
    assert.equal(frame.id,id);
    assert(!frame.error);
    return frame.result;
  }
  async function tool(name,args={},fail=false){
    const r=await rpc("tools/call",{name,arguments:args});
    assert.equal(r.isError,fail,name);
    if(fail)assert(!r.structuredContent);
    else assert.deepEqual(JSON.parse(r.content[0].text),r.structuredContent);
    return r.structuredContent;
  }
  await rpc("initialize",{protocolVersion:"2025-06-18",capabilities:{},clientInfo:{name:"isolated",version:"1"}});
  await rpc("notifications/initialized",{},true);
  const caps=await tool("list_capabilities");
  assert(caps.separateKeyDirectory&&caps.oauthExchange&&caps.watchEnabled&&!caps.collect&&!caps.macOperations);
  const {environment,provider}=await tool("get_deployment");
  const {requestGuard}=await tool("get_status");
  const args={environment,provider,requestGuard};
  const receipt=await tool("request_grant",args);
  const {grantId}=receipt;
  assert.equal(grantId,state().gid);
  assert.deepEqual(receipt,status());
  // Discovery and thread channels share a server, but only the original
  // submitter may request a link even if the other knows the full ID.
  const ownerChannel=sid;
  sid=undefined;
  await rpc("initialize",{protocolVersion:"2025-06-18",capabilities:{},clientInfo:{name:"observer",version:"1"}});
  await rpc("notifications/initialized",{},true);
  assert.notEqual(sid,ownerChannel);
  await tool("get_status",{resumeId:grantId,reviewId:grantId},true);
  await tool("get_status",{resumeId:"cg-"+profile.owner},true);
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
  assert.deepEqual(sequence,["health","request"]);
  assert.deepEqual(await tool("get_status"),receipt);
  await tool("get_status",{reviewId:grantId},true);
  sid=ownerChannel;
  await verifyLookup(tool,receipt);
  await tool("request_grant",args,true);
  const pending=await tool("wait_for_approval",{grantId,maxChecks:1});
  assert.equal(pending.remoteState,"pending");
  assert(!pending.readGuard&&!pending.readPerformed);
  assert.deepEqual(sequence,["health","request","watch"]);
  const decision=await tool("wait_for_approval",{grantId,maxChecks:1});
  assert.equal(decision.remoteState,"approved");
  await tool("get_status",{reviewId:grantId},true);
  assert.equal(decision.readPerformed,false);
  assert(!decision.readGuard);
  await tool("read_approved_models",{grantId,readGuard:requestGuard},true);
  assert.deepEqual(await tool("get_status"),receipt);
  assert.deepEqual(sequence,["health","request","watch","watch"]);
  assert.equal(state().calls,0);
  assert.equal(state().failed,false);
};
