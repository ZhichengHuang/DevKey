"""Compare synthetic results with ShipKey syncTarget and buildStatus.

Pass --op-fixtures instead of a helper to emit the isolated 1Password matrix
for the Rust adapter tests. Only synthetic values are used in either mode.
"""
import hashlib
import json
import os
from pathlib import Path
import pty
import select
import time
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


def offline(row, salt="b" * 32):
    """Portable demo when an upstream checkout isn't supplied."""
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



USER = "1194ff34-5ab1-4000-8093-c64fbbd2b359"
FOLDER = "62b0293a-f456-475f-ac46-0b08b26c801a"
BW = """#!/bin/sh
set -eu
test "$PWD" = /
test "$BW_SESSION" = CANARY
test "$PATH" = /usr/bin:/bin
test "$BW_NOINTERACTION" = true
test -z "${NODE_OPTIONS-}${SHIPKEY_LEDGER-}"
echo CANARY >&2
case "$*" in
    status) key=status ;;
    'list folders') key=folders ;;
    'list items --folderid UUID') key=items ;;
    *) echo forbidden >> "$HOME/seen"; exit 5 ;;
esac
if test -f "$HOME/$key.seen"; then key=$key-again; fi
echo "$key" >> "$HOME/seen"
: > "$HOME/$key.seen"
if test "$key" = items && test -f "$HOME/drift"; then
    echo ' ' >> "$HOME/.shipkey/synced.json"
fi
/bin/cat "$HOME/$key.json"
""".replace("UUID", FOLDER)


def terminal(helper, root, home, stage, digest, cancel):
    args = [helper, "vault", "bw-ledger-status", stage, USER, FOLDER, digest]
    environment = dict(HOME=str(home), PATH=str(root), BW_SESSION="CANARY",
                       NODE_OPTIONS="CANARY", SHIPKEY_LEDGER="CANARY")
    answer = ("cancel\n" if cancel else f"COMPARE {stage} 6c801a\n").encode()
    denied = subprocess.run(args, cwd=root, env=environment, input=answer, capture_output=True, timeout=8)
    assert denied.returncode == 1 and not denied.stdout and b"terminal" in denied.stderr
    assert not (home / "seen").exists()
    master, slave = pty.openpty()
    try:
        raw = bytearray()
        with subprocess.Popen(args, cwd=root, env=environment,
                              stdin=slave, stdout=slave, stderr=slave) as child:
            deadline = time.monotonic() + 25
            answered = False
            try:
                while True:
                    assert time.monotonic() < deadline and len(raw) < 65536
                    if select.select([master], [], [], 0.04)[0]:
                        raw.extend(os.read(master, 8192))
                        if not answered and b"to compare records." in raw:
                            assert not (home / "seen").exists()
                            os.write(master, answer)
                            answered = True
                    elif child.poll() is not None:
                        break
            finally:
                if child.poll() is None:
                    child.kill()
            assert answered
            return child.wait(), raw
    finally:
        os.close(master)
        os.close(slave)


def vault(helper, row, expected, home, mode="normal"):
    ledger = Path(row["path"])
    root = ledger.parent
    stage = row["env"]
    folder = home / ".local/bin"
    folder.mkdir(parents=True)
    for d in (folder, folder.parent):
        d.chmod(0o700)
    exe = folder / "bw"
    exe.write_text(BW)
    exe.chmod(0o700)
    digest = hashlib.sha256(exe.read_bytes()).hexdigest()
    record = home / ".shipkey/synced.json"
    record.parent.mkdir(mode=0o700)
    record.write_bytes(ledger.read_bytes())
    record.chmod(0o600)
    data = json.loads(record.read_bytes())
    status = dict(userId=USER, serverUrl=None, status="unlocked", lastSync="2026-01-01")
    folders = [dict(name="Synthetic", id=FOLDER)]
    fields = [dict(name=f"fixture-{stage}.{k}", type=1, value=v) for k, v in row["local"].items()]
    fields.append(dict(name="fixture-qa.ALPHA", type=1, value="CANARY-OTHER-ENV"))
    item = dict(object="item", name="Example", id="68b73687-5007-4e1f-8291-c872c2857e11",
                folderId=FOLDER, type=2, secureNote=dict(type=0), reprompt=0, fields=fields,
                notes="CANARY", passwordHistory=[dict(password="CANARY")])
    final = dict(item)
    if mode == "race":
        final["revisionDate"] = "2026-01-02"
    if mode == "redacted":
        fields[0]["value"] = None
    if mode == "ambiguous":
        fields.append(fields[0])
    if mode == "misplaced":
        item["name"] = "Another"
    if mode == "absent":
        fields.pop(0)
    if mode == "drift":
        (home / "drift").touch()
    if mode == "pending":
        (folder.parent / "devkey-bw-edit.pending").touch()
    if mode == "no-records":
        record.write_text(json.dumps(dict(salt=data["salt"], entries={})))
    if mode == "linked":
        record.rename(home / "other")
        record.symlink_to(home / "other")
    files = dict(status=status, folders=folders, items=[item])
    for k, value in files.items():
        (home / (k + ".json")).write_text(json.dumps(value))
        after = [final] if k == "items" else value
        if k == "status" and mode == "switch":
            after = dict(status, userId=FOLDER)
        (home / (k + "-again.json")).write_text(json.dumps(after))
    before = {p.name: p.read_bytes() for p in root.iterdir()}
    snapshot = record.read_bytes()
    code, raw = terminal(helper, root, home, stage, digest, mode == "cancel")
    assert before == {p.name: p.read_bytes() for p in root.iterdir()}
    assert record.read_bytes() == snapshot + (b" \n" if mode == "drift" else b"")
    for token in ["CANARY", "Alias", "ALPHA", "BETA", "owner/demo", "demo-worker", data["salt"],
                  *(r["fp"] for r in data["entries"].values())]:
        assert token.encode() not in raw
    seen = home / "seen"
    calls = seen.read_text().splitlines() if seen.exists() else []
    assert "forbidden" not in calls
    reports = [json.loads(line) for line in raw.splitlines() if line.startswith(b"{")]
    if mode not in ("normal", "absent"):
        assert not reports and code == 1, mode
        if mode in ("pending", "no-records", "linked", "cancel"):
            assert not calls
        return
    assert calls == ["status", "folders", "items", "status-again", "folders-again",
                     "items-again", "status-again", "folders-again"]
    report, = reports
    assert report["vaultAccessed"] and not any(report[k] for k in
        ("localFileCompared", "remoteChecked", "valuesVerified", "changed"))
    rows = [r for d in report["destinations"] for r in d["entries"]]
    assert not any("localComparison" in r for r in rows)
    if mode == "absent":
        assert [r["vaultComparison"] == "absent" for r in rows] == [False, True, True, False]
        assert report["uncomparedCount"] == 2 and code == 1
        return
    states = {"same-short-fingerprint": "in_sync", "different-short-fingerprint": "stale", None: "unknown"}
    assert [states[r.get("vaultComparison")] for r in rows] == expected
    assert report["differentCount"] == expected.count("stale")
    assert report["uncomparedCount"] == expected.count("unknown")
    assert report["attentionRequired"] == (code == 1) == (expected != ["in_sync"] * 4)


def verify_peers(helper, rows, expected, real):
    # A second, independent ShipKey ledger for every primary fixture. Preserve
    # the current local fields but change the peer's historical values/scope.
    with tempfile.TemporaryDirectory() as tmp:
        peers = []
        for row in rows:
            mode = {"missing": "other", "other": "missing"}.get(row["mode"], row["mode"])
            peer = synthetic(Path(tmp), row["config"]["backend"], row["env"], mode)
            peer["local"] = row["local"]
            if mode == "both":
                peer["values"] = row["local"]
            if mode == "changed":
                peer["values"]["BETA"] += "-prior"
            peers.append(peer)
        other = upstream(*sys.argv[2:], peers) if real else [offline(r, "c" * 32) for r in peers]
        states = {"same-short-fingerprint": "in_sync", "different-short-fingerprint": "stale", None: "unknown"}
        for row, peer, left, right in zip(rows, peers, expected, other, strict=True):
            primary, second = Path(row["path"]), Path(peer["path"])
            second.chmod(0o600)
            before = [p.read_bytes() for p in (primary, second)]
            primary_json, peer_json = map(json.loads, before)
            assert primary_json["salt"] != peer_json["salt"]
            args = [helper, "vault", "ledger-status", row["env"], primary, "--peer", second]
            for local in (False, True):
                flags = ["--compare", ".env." + row["env"]] if local else []
                result = subprocess.run(args + flags, cwd=primary.parent, env={}, stdin=subprocess.DEVNULL,
                                        capture_output=True, timeout=10)
                report = json.loads(result.stdout)
                for data in (primary_json, peer_json):
                    for text in ["CANARY", "Alias", "ALPHA", "BETA", "owner/demo", "demo-worker",
                                 data["salt"], *(r["fp"] for r in data["entries"].values())]:
                        assert text.encode() not in result.stderr + result.stdout
                assert not any(report[k] for k in ("vaultAccessed", "remoteChecked", "valuesVerified", "changed"))
                entries = [e for d in report["destinations"] for e in d["entries"]]
                assert len(entries) == 4 and report["localFileCompared"] == local
                attention = 0
                for entry, a, b in zip(entries, left, right, strict=True):
                    complete = "unknown" not in (a, b)
                    assert entry["fingerprintComparison"] == ("independent-salts" if complete else "incomplete")
                    assert ("timestampOrder" in entry) == complete
                    assert states[entry.get("localComparison")] == (a if local else "unknown")
                    assert states[entry["peer"].get("localComparison")] == (b if local else "unknown")
                    assert entry["attentionRequired"] == (not local or a != "in_sync" or b != "in_sync")
                    attention += entry["attentionRequired"]
                assert report["attentionCount"] == attention
                assert (result.returncode == 0) == (attention == 0)
                assert before == [p.read_bytes() for p in (primary, second)]
    print("Verified 120 paired positions with independent salts, with and without local comparison.")


assert __debug__ and os.getuid() != 0 and len(sys.argv) in (2, 4)
with tempfile.TemporaryDirectory() as temp:
    rows = [synthetic(Path(temp), b, e, m) for b in ("1password", "bitwarden")
            for e in ("dev", "staging", "prod") for m in ("same", "changed", "both", "other", "missing")]
    real = len(sys.argv) == 4
    expected = upstream(*sys.argv[2:], rows) if real else [offline(r) for r in rows]
    assert len(expected) == len(rows) == 30
    # The Rust 1Password adapter test reads this exact synthetic matrix.
    # In upstream mode check that its expected decisions match buildStatus.
    if sys.argv[1] == "--op-fixtures":
        fixtures = []
        for row, states in zip(rows, expected):
            if row["config"]["backend"] != "1password":
                continue
            fixtures.append(dict(config=row["config"], env=row["env"], local=row["local"],
                                 ledger=json.loads(Path(row["path"]).read_bytes()), states=states))
        assert len(fixtures) == 15
        print(json.dumps(fixtures))
        sys.exit(0)
    if real:
        with tempfile.TemporaryDirectory() as scratch:
            for row, states in zip(rows, expected):
                assert states == offline(synthetic(Path(scratch), row["config"]["backend"], row["env"], row["mode"]))
    for row, states in zip(rows, expected):
        helper = Path(sys.argv[1]).resolve(strict=True)
        verify(helper, row, states)
        if row["config"]["backend"] == "bitwarden":
            with tempfile.TemporaryDirectory() as home:
                vault(helper, row, states, Path(home).resolve())
            if row["env"] == "dev" and row["mode"] == "same":
                for mode in ("absent", "cancel", "race", "switch", "pending", "drift", "linked",
                             "redacted", "ambiguous", "misplaced", "no-records"):
                    with tempfile.TemporaryDirectory() as home:
                        vault(helper, row, states, Path(home).resolve(), mode)
    verify_peers(helper, rows, expected, real)
    print("Verified 60 Bitwarden destination positions and 11 isolation, uncertainty and refusal scenarios.")
    print("Verified 120 destination positions in 30 synthetic projects against",
          "ShipKey syncTarget and buildStatus." if real else "offline ledger fixtures.")
