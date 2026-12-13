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
    endpoints = {
        "openai": "https://api.openai.com/v1/models",
        "anthropic": "https://api.anthropic.com/v1/models",
        "xai": "https://api.x.ai/v1/models",
        "deepseek": "https://api.deepseek.com/v1/models",
        "openrouter": "https://openrouter.ai/api/v1/models",
        "gemini": "https://generativelanguage.googleapis.com/v1beta/models",
    }
    for provider, endpoint in endpoints.items():
        # Modify only the pinned test fixture. Keep the real issuer, token
        # parser, gateway and the cross-provider negative case in the loop.
        program = (source.replace("https://api.openai.com/v1/models", "UPSTREAM_URL")
                   .replace("anthropic", "OTHER_PROVIDER").replace("openai", provider)
                   .replace("OTHER_PROVIDER", "openai" if provider == "anthropic" else "anthropic")
                   .replace("OPENAI", provider.upper()).replace("UPSTREAM_URL", endpoint))
        if provider in ("anthropic","gemini"):
            header = "x-api-key" if provider == "anthropic" else "x-goog-api-key"
            program = program.replace('get("authorization"),"Bearer synthetic_service_credential"',
                                      f'get("{header}"),"synthetic_service_credential"')
        if provider == "gemini":
            program = (program.replace("/gemini/v1/models", "/gemini/v1beta/models")
                       .replace('{"data":[{"id":"example"}]}','{"models":[{"name":"models/example"}]}')
                       .replace('{data:[{id:"example"}]}','{data:[{id:"models/example"}]}'))
        if provider == "openrouter":
            program = (program.replace('{"id":"example"}', '{"id":"org/example:free"}')
                       .replace('{id:"example"}', '{id:"org/example:free"}'))
        test = root / "run.cjs"
        test.write_text(program)
        subprocess.run(["node", test, accounts, edge], check=True, timeout=90)
