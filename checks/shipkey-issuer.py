"""Run from trusted DevKey source. Pass trusted ShipKey checkout, accounts and edge package dirs.
Use --check-fixture to check the local fixture only.
Node 24, NODE_PATH containing miniflare@5.20261208.1. No external provider used.
"""
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile

fixture_only = sys.argv[1:] == ["--check-fixture"]
if not __debug__ or (not fixture_only and len(sys.argv) != 4):
    sys.exit(__doc__)

def verified(name, expected):
    data = Path(name).read_bytes()
    if hashlib.sha256(data).hexdigest() != expected:
        raise SystemExit(f"Unexpected input digest for {name}. Review the source before updating its pin.")
    return data.decode()

source = verified("cloud/check-grants.cjs", "010898ccb16787b282f6d81f5b27a928077f171471341a90f8aaa6b192b8e0ed")
# Only the catalog fixture is rewritten for each provider. The opt-in D1
# history cases need their original SQL files and paid-provider settings.
# The kit runs those separately from the unmodified source tree.
start = source.index("async function checkHistory(")
end = source.index("async function run(){", start)
source = (source[:start] + source[end:]).replace("  await checkHistory(root,bindings,opts);\n", "", 1)
if hashlib.sha256(source.encode()).hexdigest() != "4d5cc1813bace619070ffa6eaec02d5c5d01fd787d43abdae59e97f21a6f6de9":
    sys.exit("Provider comparison fixture differs from the reviewed catalog cases.")
if fixture_only:
    print("Verified the pinned local catalog fixture.")
    sys.exit(0)

upstream, accounts, edge = (Path(a).resolve(strict=True) for a in sys.argv[1:])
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
        "fish": "https://api.fish.audio/model",
        "ark": "https://ark.cn-beijing.volces.com/api/v3/models",
        "elevenlabs": "https://api.elevenlabs.io/v1/models",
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
        if provider == "fish":
            program = (program.replace("/fish/v1/models", "/fish/model")
                       .replace('{"data":[{"id":"example"}]}','{"items":[{"_id":"example","visibility":"public"}]}'))
        if provider == "ark":
            program = program.replace("/ark/v1/models", "/ark/api/v3/models")
        if provider == "elevenlabs":
            program = (program.replace('get("authorization"),"Bearer synthetic_service_credential"',
                                      'get("xi-api-key"),"synthetic_service_credential"')
                       .replace('{"data":[{"id":"example"}]}','[{"model_id":"example"}]'))
        if provider == "gemini":
            program = (program.replace("/gemini/v1/models", "/gemini/v1beta/models")
                       .replace('{"data":[{"id":"example"}]}','{"models":[{"name":"models/example"}]}')
                       .replace('{data:[{id:"example"}]}','{data:[{id:"models/example"}]}'))
        if provider == "openrouter":
            program = (program.replace('{"id":"example"}', '{"id":"org/example:free"}')
                       .replace('{id:"example"}', '{id:"org/example:free"}'))
        test = root / "run.cjs"
        test.write_text(program)
        result = subprocess.run(["node", test, accounts, edge], check=True,
                                stdout=subprocess.PIPE, text=True, timeout=90)
        lines = result.stdout.splitlines()
        assert lines.count(f"ShipKey 5f0f7d6 checked seven grant cases for {provider}") == 1
        for policy in ("closed", "approved", "open"):
            assert lines.count(f"Verified read-only registration checks with policy {policy}.") == 1
        assert lines.count("Verified 19 unclaimed catalog receipt requests.") == 1
        assert lines.count("Verified 20 catalog page requests with changing membership.") == 1
        assert lines.count("Verified 15 isolated catalog inbox requests.") == 1
        assert lines.count("Verified 15 scoped catalog count requests.") == 1
        assert lines.count("Verified 123 isolated account and catalog grant requests.") == 1
        print(result.stdout, end="", flush=True)
    print("Verified 63 ShipKey grant checks across nine providers.")

# Exercise the actual pinned WagServer against a separate local D1 schema.
subprocess.run(["node", Path(__file__).with_name("shipkey-oauth.cjs"), upstream, accounts],
               check=True, timeout=90)

# The standalone gateway also accepts the pinned reference issuer, independently
# of the provider binding that supplies outbound credentials.
catalog = Path("edge/check.cjs").resolve(strict=True)
result = subprocess.run(["node", catalog, "--federated", upstream], cwd=edge,
                        check=True, stdout=subprocess.PIPE, text=True, timeout=120)
assert result.stdout.splitlines() == [
    "Verified 110 federated catalog binding requests with ShipKey 5f0f7d6 signatures and revocations."
]
print(result.stdout, end="", flush=True)
