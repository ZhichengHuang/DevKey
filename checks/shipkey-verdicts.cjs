// Node 24 + Miniflare for the pinned reference loader. No provider or cloud calls.
const assert=require("node:assert/strict");
const {cpSync,mkdirSync,mkdtempSync,rmSync,writeFileSync}=require("node:fs");
const {join,resolve}=require("node:path");
const {tmpdir}=require("node:os");
const {spawnSync}=require("node:child_process");
const {reference}=require("../edge/check-pool.cjs");
async function main(){
  assert(process.argv.length===3,"expected a trusted ShipKey 5f0f7d6 directory");
  const {pools}=await reference(resolve(process.argv[2]));
  const rows=[];
  for(const now of [1700000000000,1709164800123,1893456000999]){
    for(const status of [200,400,401,402,403,404,429,503]){
      for(const body of ["","permission denied","Insufficient_Quota","INSUFFICIENT_BALANCE",
        "Insufficient Balance","Credit balance is TOO low","exceeded your current quota","Out Of Credits"]){
        const headers=new Headers();
        const verdict=pools.readVerdict(status,headers,body,now);
        rows.push({status,body,headers:[...headers],now,expected:verdict.seconds??null});
      }
    }
  }
  // Check headers at different sub-second boundaries independently of quota markers.
  const extra=[];
  for(const now of [1700000000000,1709164800123,1893456000999]){
    const date=offset=>new Date(now+offset);
    const resets={"anthropic-ratelimit-requests-reset":date(9000).toISOString(),
      "anthropic-ratelimit-tokens-reset":date(17001).toISOString()};
    const examples=["0","0.25","1","1.1","60","21600","21601","999999","invalid",
      date(6000).toUTCString(),date(-6000).toUTCString(),date(12345).toISOString()].map(v=>({"retry-after":v}));
    examples.push(resets,{...resets,"retry-after":"2"},{...resets,"retry-after":"invalid"},
      {"anthropic-ratelimit-tokens-reset":date(-100).toISOString()});
    for(const values of examples){
      const headers=new Headers(values);
      const verdict=pools.readVerdict(429,headers,"",now);
      extra.push({status:429,headers:[...headers],body:"",now,expected:verdict.seconds});
    }
  }
  rows.push(...extra);
  const root=resolve(__dirname,"..");
  const temp=mkdtempSync(join(tmpdir(),"devkey-verdicts-"));
  try{
    for(const dir of ["edge","edge/pools","cloud/routes","gateway","protocol"]){
      const dest=join(temp,dir);
      mkdirSync(dest,{recursive:true});
      for(const name of ["Cargo.toml","src"])cpSync(join(root,dir,name),join(dest,name),{recursive:true});
    }
    cpSync(join(root,"edge/Cargo.lock"),join(temp,"edge/Cargo.lock"));
    const tests=join(temp,"edge/tests");
    mkdirSync(tests);
    cpSync(join(__dirname,"shipkey-verdicts.rs"),join(tests,"verdicts.rs"));
    writeFileSync(join(tests,"cases.json"),JSON.stringify(rows));
    const result=spawnSync("cargo",["test","--locked","--offline","--test","verdicts"],{
      cwd:join(temp,"edge"),encoding:"utf8",timeout:180000,
      env:{...process.env,CARGO_TARGET_DIR:join(temp,"target"),CARGO_PROFILE_TEST_DEBUG:"0"}
    });
    if(result.error)throw result.error;
    assert.equal(result.status,0,result.stdout+result.stderr);
    assert.match(result.stdout,/test compare_provider_deadlines \.\.\. ok/);
    console.log("Verified "+rows.length+" ShipKey and Rust cooldown decisions including "+extra.length+" reset and Retry-After cases.");
  }finally{rmSync(temp,{recursive:true,force:true})}
}
main().catch(e=>{console.error(e);process.exitCode=1});
