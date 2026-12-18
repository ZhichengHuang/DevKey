"""Compare offline DevKey results with ShipKey syncTarget and buildStatus using only fixtures."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
ADAPTER = """
import {Ledger, ledgerKey} from "./src/ledger.ts";
import {configuredSecretRefs} from "./src/config.ts";
import {syncTarget} from "./src/commands/sync.ts";
import {buildStatus} from "./src/commands/status.ts";
const output = [];
const print = console.log;
console.log = () => {};
for (const {config, env, mode, path, values, local} of JSON.parse(await Bun.stdin.text())) {
  const {project, vault} = config;
  const refs = configuredSecretRefs(config, env);
  const backend = {
    name: config.backend, checkStatus: async () => "ready", list: async () => [...refs.values()],
    read: async ref => values[ref.field]
  };
  const ledger = await Ledger.open(path);
  const targets = {};
  for (const [kind, mapping] of Object.entries(config.targets)) {
    const target = {
      name: kind, checkStatus: async () => "ready",
      listSecrets: async dest => Array.isArray(mapping[dest]) ? mapping[dest] : Object.keys(mapping[dest]),
      sync: async secrets => ({success:secrets.map(s=>s.name), failed:[]})
    };
    targets[kind] = target;
    if (mode === "missing" && kind === "github") continue;
    const failed = await syncTarget(target,mapping,refs,backend,
      {ledger,project,target:kind,env:mode === "other" && kind === "cloudflare" ? "unrelated" : env});
    if (failed) throw new Error("unexpected synthetic sync failure");
  }
  await ledger.save();
  const result = await buildStatus({project,vault,config},env,{
    backend:{...backend,read:async ref=>local[ref.field]},targets,ledger:await Ledger.open(path),
    scanResult:{groups:[]},gitState:async()=>{throw new Error("unexpected file lookup")}
  });
  output.push(result.targets.flatMap(t=>t.destinations.flatMap(d=>d.secrets.map(s=>s.state))));
}
print(JSON.stringify(output));
"""


def synthetic(root, backend, env, mode):
    project = root / (backend + "-" + env + "-" + mode)
    project.mkdir(mode=0o700)
    config = dict(project="fixture", vault="Synthetic", backend=backend,
                  providers={"Example": dict(fields=["ALPHA", "BETA"])},
                  targets={"github": {"owner/demo": {"Alias": "BETA", "SECOND": "ALPHA"}},
                           "cloudflare": {"demo-worker": ["ALPHA", "BETA"]}})
    values = {"ALPHA": "CANARY-01", "BETA": "CANARY-02"}
    local = {**values}
    if mode in ("changed", "both"):
        local["ALPHA"] += "-new"
    if mode == "both":
        local["BETA"] += "-new"
    return dict(config=config, env=env, mode=mode, path=str(project / "synced.json"),
                values=values, local=local)


def offline(row):
    """Portable demo when an upstream checkout isn't supplied."""
    salt = "b" * 32
    entries, expected = {}, []
    for kind, mapping in row["config"]["targets"].items():
        for dest, fields in mapping.items():
            for name in fields:
                if kind == "github" and row["mode"] == "missing":
                    expected.append("unknown")
                    continue
                field = name if isinstance(fields, list) else fields[name]
                key = "\0".join(["fixture", kind, dest, name])
                env = "unrelated" if kind == "cloudflare" and row["mode"] == "other" else row["env"]
                value = row["values"][field]
                fp = hashlib.sha256((salt + "\0" + value).encode()).hexdigest()[:8]
                entries[key] = dict(env=env, fp=fp, at="2025-01-01T00:00:00.000Z")
                expected.append("unknown" if env != row["env"] else
                                "in_sync" if value == row["local"][field] else "stale")
    Path(row["path"]).write_text(json.dumps(dict(salt=salt, entries=entries)))
    return expected


def upstream(bun, checkout, rows):
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", REVISION, "--",
                    "packages", "src", "package.json", "bun.lock"], cwd=checkout, check=True)
    with tempfile.TemporaryDirectory() as home:
        data = subprocess.check_output([bun, "--no-env-file", "--no-install", "-e", ADAPTER],
                                       env=dict(PATH=home, HOME=home), cwd=checkout,
                                       input=json.dumps(rows).encode(), timeout=60)
    return json.loads(data)


def verify(helper, row, expected):
    ledger = Path(row["path"])
    root = ledger.parent
    ledger.chmod(0o600)
    config = root / "shipkey.json"
    config.write_text(json.dumps(row["config"]))
    config.chmod(0o600)
    env = row["env"]
    source = root / (".env." + env)
    source.write_text("".join(k + "=" + v + "\n" for k, v in row["local"].items()))
    source.chmod(0o600)
    files = {p.name: p.read_bytes() for p in root.iterdir()}
    data = json.loads(ledger.read_bytes())
    result = subprocess.run([helper, "vault", "ledger-status", env, str(ledger),
                             "--compare", source.name], cwd=root, env={}, capture_output=True,
                            stdin=subprocess.DEVNULL, timeout=10)
    for text in ["CANARY", "Alias", "ALPHA", "BETA", "owner/demo", "demo-worker", data["salt"],
                 *(r["fp"] for r in data["entries"].values())]:
        assert text.encode() not in result.stderr + result.stdout
    report = json.loads(result.stdout)
    assert not any(report[k] for k in ("vaultAccessed", "remoteChecked", "valuesVerified", "changed"))
    states = {"same-short-fingerprint": "in_sync", "different-short-fingerprint": "stale", None: "unknown"}
    actual = [states[entry.get("localComparison")] for dest in report["destinations"]
              for entry in dest["entries"]]
    assert actual == expected and len(actual) == 4
    assert report["differentCount"] == expected.count("stale")
    assert report["uncomparedCount"] == expected.count("unknown")
    assert (result.returncode == 0) == (expected == ["in_sync"] * 4)
    assert files == {p.name: p.read_bytes() for p in root.iterdir()}


assert __debug__ and os.getuid() != 0 and len(sys.argv) in (2, 4)
with tempfile.TemporaryDirectory() as temp:
    rows = [synthetic(Path(temp), b, e, m) for b in ("1password", "bitwarden")
            for e in ("dev", "staging", "prod") for m in ("same", "changed", "both", "other", "missing")]
    real = len(sys.argv) == 4
    expected = upstream(*sys.argv[2:], rows) if real else [offline(r) for r in rows]
    assert len(expected) == len(rows) == 30
    for row, states in zip(rows, expected):
        verify(Path(sys.argv[1]).resolve(strict=True), row, states)
    print("Verified 120 destination positions in 30 synthetic projects against",
          "ShipKey syncTarget and buildStatus." if real else "offline ledger fixtures.")
