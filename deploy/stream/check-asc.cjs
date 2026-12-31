// Connect the test-only Rust loopback adapter to a real local Wasm gateway.
const assert=require("node:assert/strict");
const {createServer}=require("node:http");
const {once}=require("node:events");
const {resolve}=require("node:path");
const {spawn,spawnSync,execFileSync}=require("node:child_process");
const {randomBytes}=require("node:crypto");
const {fixture,host,id,bundleId,publicKey:wrongKey,report,url,apple}=require("../../edge/check-asc.cjs");
function compile(example,...args){
  const out=execFileSync("cargo",[...args,"--example",example,"--locked","--offline","--manifest-path",
    resolve(__dirname,"Cargo.toml"),"--message-format=json"],{encoding:"utf8",timeout:180000,maxBuffer:16*1024*1024});
  const bins=out.trim().split("\n").map(l=>JSON.parse(l).executable).filter(Boolean);
  assert.equal(bins.length,1);return bins[0];
}
async function main(){
  const root=process.argv[2];
  assert(root);
  const cli=compile("devkey-asc","build"),test=compile("devkey-asc","test","--no-run");
  const signer=compile("devkey-asc-issuer","build");
  const seed=randomBytes(32);
  const invoke=(args,input=seed)=>spawnSync(signer,args,{input,encoding:"utf8",timeout:5000});
  const publicKey=invoke(["public"]).stdout.trim();
  assert(/^[A-Za-z0-9_-]{43}$/.test(publicKey));
  const seen=new Set();
  function issue(key,appId){
    const expected=invoke(["public"],key).stdout.trim();
    const issued=invoke(["issue",host,"demo",appId,bundleId,expected],key);
    assert.equal(issued.status,0);
    assert(!issued.stderr.includes("sk1.")&&!issued.stdout.includes(key.toString("base64url")));
    const record=JSON.parse(issued.stderr);
    assert.equal(record.exp-record.iat,60);
    assert(/^asc-[A-Za-z0-9_-]{24}$/.test(record.gid)&&!seen.has(record.gid));
    seen.add(record.gid);
    return {grant:issued.stdout.trim(),gid:record.gid};
  }
  const args=[host,"demo",id,bundleId,publicKey];
  for(const broken of [randomBytes(31),randomBytes(33),randomBytes(32)]){
    const invalid=invoke(["issue",...args],broken);
    assert.equal(invalid.status,1);assert(!invalid.stdout&&!invalid.stderr.includes("sk1."));
  }
  assert.equal(invoke(["issue",host,"demo",id,bundleId,wrongKey]).status,1);
  const plan=JSON.parse(execFileSync(cli,["inspect",...args],{encoding:"utf8"}));
  assert.deepEqual(plan,{audience:url,environment:"demo",method:"GET",provider:"asc",issuer:publicKey,
    upstream:apple,appId:id,bundleId});
  const invalid=spawnSync(cli,["check",...args],{input:"private-canary",encoding:"utf8"});
  assert.equal(invalid.status,1);assert(!invalid.stdout&&!invalid.stderr.includes("private-canary"));
  await fixture(root,"individual",async({dispatch,publish,setMode,count})=>{
    let grant,scenario,received,failed=false;
    const server=createServer(async(req,res)=>{
      try{
        received++;
        assert.equal(req.method,"GET");
        assert.equal("https:/"+req.url,url);
        assert.equal(req.headers.authorization,"Bearer "+grant);
        if(scenario==="redirect"){res.writeHead(302,{location:"/blocked"});res.end();return;}
        const response=await dispatch(url,{authorization:req.headers.authorization});
        const text=await response.text();
        if(response.status===200)assert.deepEqual(JSON.parse(text),report);
        res.writeHead(response.status,{"content-type":"application/json","cache-control":scenario==="cache"?"public":"no-store"});
        res.end(scenario==="extra"?JSON.stringify({...report,error:"wrong"}):text);
      }catch{failed=true;res.writeHead(500);res.end()}
    });
    try{
      server.listen(0,"127.0.0.1");await once(server,"listening");
      for(scenario of ["ok","wrong-app","wrong-grant","revoked","mismatch","redirect","extra","cache","other-app","rollback"]){
        const local=scenario.startsWith("wrong-"),before=count();
        const issued=issue(scenario==="wrong-grant"?randomBytes(32):seed,scenario==="wrong-app"?id+"1":id);
        grant=issued.grant;
        received=0;setMode(scenario);
        await publish(scenario==="revoked"?[issued.gid]:[]);
        const child=spawn(test,["isolated_worker","--ignored","--exact"],{timeout:30000,env:{...process.env,
          DEVKEY_TEST_LOOPBACK:"127.0.0.1:"+server.address().port,DEVKEY_TEST_GRANT:grant,
          DEVKEY_TEST_ISSUER:publicKey,DEVKEY_TEST_OUTCOME:local?"invalid":scenario==="ok"?"ok":"lost"}});
        let out="";for(const pipe of [child.stdout,child.stderr])pipe.on("data",x=>out+=x);
        const [code]=await once(child,"close");
        assert(!failed&&!out.includes(grant));assert.equal(code,0,scenario);
        assert(out.includes("1 passed"));assert.equal(received,local?0:1);
        assert.equal(count()-before,local||scenario==="revoked"||scenario==="redirect"?0:1);
      }
      assert.equal(count(),6);
    }finally{server.close()}
  },publicKey);
  console.log("Verified 10 Rust ASC issuer and client cases with 6 isolated Apple lookups.");
}
main().catch(e=>{console.error(e);process.exitCode=1});
