"""Run from trusted DevKey source. Pass trusted ShipKey checkout, accounts and edge package dirs.
Node 24, NODE_PATH containing miniflare@5.20261208.1. No external provider used.
"""
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile

upstream, accounts, edge = (Path(a).resolve(strict=True) for a in sys.argv[1:])
def verified(name, expected):
    data = Path(name).read_bytes()
    if hashlib.sha256(data).hexdigest() != expected:
        raise SystemExit("Unexpected input digest")
    return data.decode()

source = verified("cloud/check-grants.cjs", "5c8c6e9fc1bfb26d2de3272f00573c0cdf0e612446ca96d152e8fa748ba576d7")
token = verified(upstream / "packages/gateway/src/token.ts",
                 "4f99f0aeaa53eda384ed981c150853d5575fe828abf5cd660fbb78eda61c4a77")
extra = """
    const api = await import("./token.mts");
    const rule = {key:issuerPublic, audience:aud, gidPrefix:"cg-", maxSeconds:60,
      providers:[target.provider], origin:"test"};
    async function verifyWith(changes, at=Date.now(), value=token) {
      return api.verifyGrantToken(value, api.parseKeyRules([{...rule,...changes}]), at);
    }
    assert.deepEqual(await verifyWith({}), {...claims, origin:"test"});
    for (const change of [{audience:"https://"+gateway}, {gidPrefix:"pg-"},
        {key:poolKey.publicKey.export({format:"jwk"}).x}]) {
      assert.equal(await verifyWith(change),null);
    }
    assert.deepEqual((await verifyWith({providers:["other"]})).p,[]);
    assert.equal(await verifyWith({}, claims.exp*1000),null);
    const altered=parts.slice();
    altered[1]=b64(JSON.stringify({...claims,env:"different"}));
    assert.equal(await verifyWith({}, Date.now(), altered.join(".")),null);
    console.log("ShipKey 5f0f7d6 checked seven grant cases for "+target.provider);
"""
marker = '    const claims=JSON.parse(Buffer.from(parts[1],"base64url"));'
assert source.count(marker) == 1
source = source.replace(marker, marker + extra)
with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    (root / "token.mts").write_text(token)
    for provider in ("openai", "anthropic"):
        program = source
        if provider == "anthropic":
            program = (program.replace("anthropic", "OTHER_PROVIDER").replace("openai", "anthropic")
                       .replace("OTHER_PROVIDER", "openai").replace("OPENAI", "ANTHROPIC")
                       .replace('get("authorization"),"Bearer synthetic_service_credential"',
                                'get("x-api-key"),"synthetic_service_credential"'))
        test = root / "run.cjs"
        test.write_text(program)
        subprocess.run(["node", test, accounts, edge], check=True, timeout=90)
