"""Compare ShipKey's destination selection using synthetic, identity-only vault readers."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
ADAPTER = """
import {configuredSecretRefs} from "./src/config.ts";
import {readDestinationSecrets} from "./src/commands/sync.ts";
const rows = [];
for (const {config, env, selection} of JSON.parse(await Bun.stdin.text())) {
    const backend = {
        name: config.backend,
        read: async r => r.field,
        ...(config.backend === "1password" ? {readRaw: async r => r.split("/").at(-1)} : {}),
    };
    const {secrets, failed} = await readDestinationSecrets(
        selection, configuredSecretRefs(config, env), backend);
    rows.push({pairs: secrets.map(s => [s.name, s.value]), errors: failed.length});
}
console.log(JSON.stringify(rows));
"""
A, B, C = "DEMO_FIRST", "DEMO_SECOND", "DEMO_ALIAS"


def examples():
    for backend in ("1password", "bitwarden"):
        for kind, dest in (("github", "owner/demo-repo"), ("cloudflare", "demo-worker")):
            for env in ("dev", "prod", "staging"):
                direct = "op://Demo Vault/Example/demo-" + env + "/" + A
                choices = [
                    ([B, A], [(B, B), (A, A)], "match"),
                    ({B: A, A: B}, [(B, A), (A, B)], "match"),
                    ({C: B, B: B}, [(C, B), (B, B)], "match"),
                    ({A: "TYPO"}, [(A, A)], "stricter"),
                    ({C: "TYPO"}, [], "refused"),
                    ([direct], [], "refused"),
                    ({C: direct}, [(C, A)], "match") if backend == "1password" else
                    ({C: direct}, [], "refused"),
                    ({C: direct.replace("demo-", "other-")}, [(C, A)], "stricter") if backend == "1password" else
                    ({C: "missing", A: A}, [(A, A)], "refused"),
                    ({C: direct.replace("-" + env + "/", "-other/")}, [(C, A)], "stricter") if backend == "1password" else
                    ([A, "MISSING"], [(A, A)], "refused"),
                ]
                for selection, expected, behavior in choices:
                    config = dict(project="demo", vault="Demo Vault", backend=backend,
                                  providers=dict(Example=dict(fields=[A, B])),
                                  targets={kind: {dest: selection}})
                    yield dict(config=config, env=env, selection=selection), kind, dest, expected, behavior


def upstream(bun, checkout, rows):
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", REVISION, "--",
                    "packages", "src", "package.json", "bun.lock"], cwd=checkout, check=True)
    with tempfile.TemporaryDirectory() as home:
        raw = subprocess.check_output([bun, "--no-env-file", "--no-install", "-e", ADAPTER],
                                      cwd=checkout, env=dict(PATH=home, HOME=home),
                                      input=json.dumps([r[0] for r in rows]).encode(), timeout=60)
    return json.loads(raw)


def verify(helper, folder, row, upstream_result):
    case, kind, dest, pairs, behavior = row
    if upstream_result is not None:
        assert upstream_result == dict(pairs=[list(p) for p in pairs], errors=int(behavior == "refused"))
    config = case["config"]
    path = folder / "shipkey.json"
    original = json.dumps(config).encode()
    path.write_bytes(original)
    path.chmod(0o600)

    def invoke(command, success, names=None):
        proc = subprocess.run([helper, "vault", command, case["env"], kind, dest],
                              input=b"" if names is None else json.dumps(names).encode(),
                              cwd=folder, env={}, capture_output=True, timeout=10)
        assert proc.returncode == (0 if success else 1)
        for token in ["DEMO_", "Demo Vault", "TYPO", "op://", dest]:
            assert token.encode() not in proc.stdout + proc.stderr
        assert path.read_bytes() == original and list(folder.iterdir()) == [path]
        return proc.stdout

    data = invoke("target", behavior == "match")
    if behavior != "match":
        assert not data
        return
    selection = case["selection"]
    expected = dict(backend=config["backend"], target=kind, requiredNames=len(pairs),
                    sourceFields=len({source for _, source in pairs}),
                    renamed=sum(name != source for name, source in pairs),
                    directReferences=int("op://" in json.dumps(selection)),
                    checkedNames=False, sourceIdentityVerified=False, valuesVerified=False, changed=False)
    assert json.loads(data) == expected
    ordered = pairs if isinstance(selection, list) else sorted(pairs)
    for missing in range(len(pairs) + 1):
        names = [dict(name=name.lower()) if kind == "github" else dict(name=name, type="secret_text")
                 for i, (name, _) in enumerate(ordered, 1) if i != missing]
        raw = invoke("audit", not missing, names[::-1])
        assert json.loads(raw) == dict(expected, checkedNames=True, matchedNames=len(names),
                                      additionalNames=0, missingPositions=[missing] if missing else [])


if __name__ == "__main__":
    if os.geteuid() == 0 or not __debug__ or len(sys.argv) not in (2, 4):
        sys.exit("Run as a regular user with HELPER [BUN TRUSTED_SHIPKEY_CHECKOUT].")
    rows = list(examples())
    reference = upstream(*[Path(a).resolve(strict=True) for a in sys.argv[2:]], rows) if len(sys.argv) == 4 else [None] * len(rows)
    with tempfile.TemporaryDirectory() as folder:
        for row, result in zip(rows, reference, strict=True):
            verify(Path(sys.argv[1]).resolve(strict=True), Path(folder), row, result)
    assert len(rows) == 108
    assert [sum(r[-1] == mode for r in rows) for mode in ("match", "stricter", "refused")] == [42, 24, 42]
    if len(sys.argv) == 4:
        print("Compared 108 destination selections with ShipKey 5f0f7d6 readDestinationSecrets.")
    print("Verified 42 destination mappings, 24 stricter refusals and 42 unresolved selections.")
