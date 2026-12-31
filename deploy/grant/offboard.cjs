// Test-only helper. Generate statements from the independent expected roster, never a DB dump.
const assert=require('node:assert/strict');
const {createHash}=require('node:crypto');
const {execFileSync}=require('node:child_process');

module.exports=({cli,db,site,target,resource},account,policy,assignments)=>{
  const input=JSON.stringify({version:1,site,target,assignments});
  const pin=createHash('sha256').update(input).digest('hex');
  const query=action=>db.prepare(execFileSync(cli,['team-'+action,resource,pin,account,policy],
    {input,encoding:'utf8',timeout:5000}));
  const scopes=assignments.filter(a=>a.account===account).map(a=>a.device??'owner').sort();
  const impact=query('impact'),offboard=query('offboard');
  assert(scopes.length>0);
  return {
    async check(expected){
      const row=await impact.first();
      assert(row);
      const {observed,...rest}=row;
      assert(Math.abs(observed-Math.floor(Date.now()/1000))<=5);
      assert.deepEqual(rest,{resource,account,policy,roster_sha256:pin,removing:scopes.length,
        other_owners:assignments.filter(a=>a.account!==account&&a.role==='owner').length,
        own_pending:0,own_approved:0,own_collected:0,
        endorsed_pending:0,endorsed_approved:0,endorsed_collected:0,...expected});
    },
    async blocked(){
      assert.equal(await impact.first(),null);
      assert.deepEqual((await offboard.all()).results,[]);
    },
    async remove(){
      const rows=(await offboard.all()).results;
      const observed=rows[0].observed;
      assert(Math.abs(observed-Math.floor(Date.now()/1000))<=5);
      assert.deepEqual(rows.sort((a,b)=>a.scope<b.scope?-1:1),scopes.map(scope=>({
        resource,owner:account,scope,roster_sha256:pin,expected_rows:scopes.length,policy,observed})));
      await this.blocked();
    }
  };
};
