// Compare a digest-pinned, import-free ShipKey reference to the actual Rust
// Worker. No Apple requests. The issuer policy here is specific to DevKey.
const assert=require("node:assert/strict");
const {readFileSync}=require("node:fs");
const {createHash}=require("node:crypto");
const {resolve}=require("node:path");
const {stripTypeScriptTypes}=require("node:module");
const {fixture,url}=require("../edge/check-asc.cjs");

async function main(){
  const [reference,worker]=process.argv.slice(2);
  const bytes=readFileSync(resolve(reference,"packages/gateway/src/token.ts"));
  assert.equal(createHash("sha256").update(bytes).digest("hex"),"4f99f0aeaa53eda384ed981c150853d5575fe828abf5cd660fbb78eda61c4a77");
  const source=stripTypeScriptTypes(bytes.toString());
  const {signGrantToken,verifyGrantToken,parseKeyRules}=await import("data:text/javascript;base64,"+Buffer.from(source).toString("base64"));
  const keys=await crypto.subtle.generateKey("Ed25519",true,["sign","verify"]);
  const key=(await crypto.subtle.exportKey("jwk",keys.publicKey)).x;
  const policy=parseKeyRules([{origin:"prod",key,gidPrefix:"asc-",maxSeconds:60,providers:["asc"],audience:url}]);
  await fixture(worker,"individual",async({check,publish,count})=>{
    const iat=Math.floor(Date.now()/1000),gid="asc-apple-test";
    const issue=fields=>signGrantToken({v:1,gid,env:"demo",p:["asc"],aud:url,iat,exp:iat+50,...fields},keys.privateKey);
    const grant=await issue({});
    assert.deepEqual((await verifyGrantToken(grant,policy)).p,["asc"]);
    await check(200,1,{grant});
    for(const changes of [{gid:"cg-app"},{p:["openai"]},{p:["asc","openai"]},{aud:url+"1"},{aud:[url]},{env:"other"},{exp:iat+61}]){
      await check(403,0,{grant:await issue(changes)});
    }
    await publish([gid]);
    await check(403,0,{grant});
    assert.equal(count(),1);
  },key);
  console.log("Verified 9 ASC requests with ShipKey signatures and one simulated Apple lookup.");
}
main().catch(err=>{console.error(err);process.exitCode=1});
