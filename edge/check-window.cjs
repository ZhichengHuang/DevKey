// Miniflare rate-limit periods start on wall-clock minute boundaries.
// Start the pair away from rollover. Never repeat or ignore a failed request.
const {setTimeout:sleep} = require("node:timers/promises");
async function sameMinute(now=Date.now,wait=sleep) {
  for (;;) {
    const remaining=60000-now()%60000;
    if(remaining>5000)return;
    await wait(remaining+50);
  }
}
module.exports={sameMinute};

if (require.main===module) {
  const assert=require("node:assert/strict");
  (async()=>{
    for(const [start,pause] of [[0,0],[54999,0],[55000,5050],[59999,51],[60000,0],[119999,51]]){
      let time=start;
      await sameMinute(()=>time,async delay=>{time+=delay});
      assert.equal(time,start+pause);
      assert.equal(Math.floor(time/60000),Math.floor((time+5000)/60000));
    }
    console.log("Verified minute-boundary scheduling for rate-limit pairs.");
  })().catch(error=>{console.error(error);process.exitCode=1});
}
