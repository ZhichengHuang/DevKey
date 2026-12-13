// Node 24, trusted pinned ShipKey sources and the locally compiled Rust CLI.
// No provider, credentials, network or configuration files are needed.
const assert=require("node:assert/strict");
const {createHash,webcrypto}=require("node:crypto");
const {readFileSync}=require("node:fs");
const {stripTypeScriptTypes}=require("node:module");
const {spawnSync}=require("node:child_process");
const {resolve}=require("node:path");
const [source,binary]=process.argv.slice(2);
assert(source && binary,"expected trusted ShipKey checkout and devkey-pools binary");
const dir=resolve(source,"packages/gateway/src");
const moduleUrl=code=>"data:text/javascript;base64,"+Buffer.from(code).toString("base64");
function checked(file,hash){
  const bytes=readFileSync(resolve(dir,file));
  assert.equal(createHash("sha256").update(bytes).digest("hex"),hash);
  return stripTypeScriptTypes(bytes.toString());
}
const token=checked("token.ts","4f99f0aeaa53eda384ed981c150853d5575fe828abf5cd660fbb78eda61c4a77");
const pool=checked("pools.ts","b3b57625964795374f2e33815872cf32c2e3a201ea4a868771a5b102a3c3e851");
async function main(){
  const api=await import(moduleUrl(pool.replace('"./token"',JSON.stringify(moduleUrl(token)))));
  const keys=await webcrypto.subtle.generateKey("Ed25519",true,["sign","verify"]);
  const key=Buffer.from(await webcrypto.subtle.exportKey("raw",keys.publicKey)).toString("base64url");
  const config={};
  const at=Date.now()-1000;
  for(const provider of ["openai","anthropic"]){
    for(const origin of ["prod","test"]){
      const name=provider+"-"+origin;
      const members=[
        {kind:"paid"},{kind:"credit",creditExpires:"2099-12-31"},
        {kind:"credit",creditExpires:"2098-12-31"},{kind:"credit"},
        {kind:"plan",weight:0.5},{kind:"plan",weight:2},{kind:"plan"},
        {kind:"credit",creditExpires:"2001-12-31"},{kind:"plan",paused:true}
      ].map((m,i)=>({...m,id:"m-"+i,account:"private-marker",secret:provider.toUpperCase()+"_"+origin.toUpperCase()+"_"+i}));
      config[name]={provider,origin,members};
    }
  }
  const envelope=await api.signPoolDocument(config,keys.privateKey,at);
  const verified=await api.verifyPoolDocument(envelope,[key],["openai","anthropic"]);
  assert.equal(verified.at,at);
  function run(provider,origin,ctx,doc=envelope,minimum=at,denied=false){
    const input=doc+"\n"+(ctx?JSON.stringify(ctx):"");
    const r=spawnSync(resolve(binary),[ctx?"preview":"verify",key,provider,origin,String(minimum)],
      {input,encoding:"utf8",timeout:5000,env:{}});
    assert.equal(r.status,denied?1:0);
    assert(!/private-marker|OPENAI_|ANTHROPIC_|m-[0-9]|demo-/i.test(r.stdout+r.stderr));
    if(denied){assert.equal(r.stdout,"");return}
    assert.equal(r.stderr,"");
    return JSON.parse(r.stdout);
  }
  let runs=0;
  for(const [name,{provider,origin,members}] of Object.entries(config)){
    const report=run(provider,origin);
    assert.deepEqual(report,{provider,origin,at,members:9,paused:1,expired:1});
    const selected=api.poolFor(verified.pools,provider,origin);
    assert.equal(selected.name,name);
    for(let i=0;i<24;i++){
      const gid="demo-"+i;
      const available=members.map((_,n)=>n+1).filter(pos=>(i+pos)%4!==0);
      const cooling=members.map((_,n)=>n+1).filter(pos=>(i*3+pos)%7===0);
      api.resetCooldowns();
      for(const pos of cooling)api.coolDown(name,members[pos-1].id,at+60000);
      const ready=new Set(available.map(pos=>members[pos-1].secret));
      const ranked=await api.rankMembers(name,selected.pool,gid,binding=>ready.has(binding),at);
      const order=ranked.map(m=>({position:members.findIndex(item=>item.id===m.id)+1,kind:m.kind}));
      assert.deepEqual(run(provider,origin,{gid,available,cooling}),{...report,order});
      runs++;
    }
  }
  const cross=structuredClone(config);
  cross["openai-prod"].members[0].secret=cross["openai-test"].members[0].secret;
  assert.throws(()=>api.parsePools(cross));
  run("openai","prod",null,await api.signPoolDocument(cross,keys.privateKey,at),at,true);
  run("openai","test",null,envelope,at+1,true);
  const bad=JSON.parse(envelope);bad.sig=bad.sig.slice(1);
  run("anthropic","prod",null,JSON.stringify(bad),at,true);
  run("anthropic","prod",{gid:"demo-0",available:[0],cooling:[]},envelope,at,true);
  assert.equal(runs,96);
  console.log("Verified 4 ShipKey pool scopes, 96 matching member orders and 4 CLI refusals.");
}
main().catch(e=>{console.error(e);process.exitCode=1});
