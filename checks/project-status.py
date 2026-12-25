"""Compare offline project reports with a pinned ShipKey using synthetic dependencies."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
ADAPTER = """
import {Ledger} from "./src/ledger.ts";
import {buildStatus, hasProblems} from "./src/commands/status.ts";
const results = [];
for (const {config, input, ledgerPath, local} of JSON.parse(await Bun.stdin.text())) {
  const {project, vault} = config;
  const {fields, env, targets} = input;
  const target = name => ({
      checkStatus: async () => "ready",
      listSecrets: async dest => targets[name]?.[dest]?.map(s => s.name) ?? null
  });
  const backend = {
      name: config.backend,
      checkStatus: async () => fields === null ? "not_logged_in" : "ready",
      list: async () => fields,
      read: async r => {
          if (!fields.some(f => f.provider === r.provider && f.field === r.field))
              throw new Error("unavailable");
          return local?.[r.field] ?? "SYNTHETIC";
      }
  };
  const report = await buildStatus({config, project, vault}, env, {
      backend, targets: {github: target("github"), cloudflare: target("cloudflare")},
      ledger: ledgerPath ? await Ledger.open(ledgerPath) : {get: () => undefined}, scanResult: {groups: []},
      gitState: async () => { throw new Error("unexpected local access"); }
  });
  results.push({
      problems: hasProblems(report),
      stored: report.fields.map(f => f.stored),
      states: report.targets.flatMap(t => t.destinations.map(d => d.secrets.map(s => s.state)))
  });
}
console.log(JSON.stringify(results));
"""
A, B = "SAMPLE_FIRST", "SAMPLE_SECOND"
REPO, WORKER = "owner/sample", "sample-worker"
MODES = ("full", "extra", "missing", "wrong", "absent", "both", "no-vault",
         "empty-vault", "empty-target", "ambiguous", "worker-case", "no-target")
STRICTER = {"ambiguous", "worker-case", "no-target"}


def sample(backend, env, mode):
    scope = dict(project="sample", vault="Test Vault")
    config = dict(**scope, backend=backend, providers={"Test Item": dict(fields=[A, B])},
                  targets={"github": {REPO: {"PRIMARY": A, "SECONDARY": B}},
                           "cloudflare": {WORKER: [B, A]}})
    fields = [dict(**scope, env=env, provider="Test Item", field=f) for f in (A, B)]
    gh = [dict(name="primary"), dict(name="SECONDARY")]
    cf = [dict(name=f, type="secret_text") for f in (B, A)]
    if mode == "extra":
        fields.append(dict(fields[0], field="ADDITIONAL"))
        gh.append(dict(name="ADDITIONAL"))
    if mode in ("missing", "both"):
        gh.pop()
    if mode == "wrong":
        fields[0]["provider"] = "Other"
    if mode in ("absent", "both"):
        fields.pop()
    if mode == "no-vault":
        fields = None
    if mode == "empty-vault":
        fields.clear()
    if mode == "empty-target":
        cf.clear()
    if mode == "ambiguous":
        fields.append(dict(fields[0], provider="Other"))
    if mode == "worker-case":
        cf[0]["name"] = B.lower()
    targets = dict(github={REPO: gh}, cloudflare={} if mode == "no-target" else {WORKER: cf})
    return dict(config=config, input=dict(**scope, backend=backend, env=env, fields=fields, targets=targets))


def upstream(bun, checkout, rows):
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", REVISION, "--",
                    "packages", "src", "package.json", "bun.lock"], cwd=checkout, check=True)
    with tempfile.TemporaryDirectory() as home:
        raw = subprocess.check_output([bun, "--no-env-file", "--no-install", "-e", ADAPTER],
                                      cwd=checkout, env=dict(PATH=home, HOME=home),
                                      input=json.dumps(rows).encode(), timeout=60)
    return json.loads(raw)


def verify(helper, root, row, mode, upstream_result):
    config = root / "shipkey.json"
    content = json.dumps(row["config"]).encode()
    config.write_bytes(content)
    config.chmod(0o600)
    result = subprocess.run([helper, "vault", "project-status", row["input"]["env"]],
                            input=json.dumps(row["input"]).encode(), cwd=root,
                            capture_output=True, timeout=10, env={})
    ok = mode in ("full", "extra")
    assert result.returncode == (0 if ok else 1), mode
    assert config.read_bytes() == content and list(root.iterdir()) == [config]
    for hidden in [A, B, B.lower(), REPO, WORKER, "PRIMARY", "Test Vault", "Test Item", "ADDITIONAL"]:
        assert hidden.encode() not in result.stdout + result.stderr
    report = json.loads(result.stdout)
    assert report["allRequiredNamesMatched"] == ok
    assert report["allListsSupplied"] == (mode not in ("no-target", "no-vault"))
    assert report["knownGaps"] == (not ok and mode not in ("no-target", "no-vault"))
    assert not any(report[k] for k in ("changed", "valuesVerified", "sourceIdentityVerified"))
    gh, cf = report["destinations"]
    assert [gh["sourceFieldPositions"], cf["sourceFieldPositions"]] == [[1, 2], [2, 1]]
    assert gh["missingPositions"] == ([2] if mode in ("missing", "both") else [])
    assert gh["additionalNames"] == int(mode == "extra")
    assert cf["missingPositions"] == {"empty-target": [1, 2], "worker-case": [1],
                                      "no-target": None}.get(mode, [])
    unavailable = {"wrong": [1], "ambiguous": [1], "absent": [2], "both": [2],
                   "empty-vault": [1, 2], "no-vault": None}.get(mode, [])
    assert gh["unmatchedSourcePositions"] == unavailable
    assert cf["unmatchedSourcePositions"] == (None if unavailable is None else
                                               sorted(3 - i for i in unavailable))
    if upstream_result is not None:
        # With no ledger there is no evidence of synchronization, even on a name match.
        assert upstream_result["problems"] == (not ok and mode not in STRICTER), mode
        stored = [mode != "no-vault" and (mode == "ambiguous" or i not in unavailable) for i in (1, 2)]
        assert upstream_result["stored"] == stored
        for target, states in zip((gh, cf), upstream_result["states"], strict=True):
            expected = []
            for i, source in enumerate(target["sourceFieldPositions"], 1):
                if i in (target["missingPositions"] or []) and mode != "worker-case":
                    expected.append("missing")
                elif not stored[source - 1] and mode != "no-vault":
                    expected.append("unreadable")
                else:
                    expected.append("unknown")
            assert states == expected, (mode, states, expected)


# A fixed record for both tools. Only the optional Bun run uses ShipKey's
# actual Ledger.open, buildStatus and hasProblems. No production vault data.
HISTORY = ("current", "changed", "both-changed", "missing-record", "other-env")
WHEN = "2025-01-02T03:04:05.000Z"


def history_case(root, row, case):
    env = row["input"]["env"]
    config = row["config"]
    old = {A: "CANARY-first", B: "CANARY-second"}
    local = old.copy()
    if case in ("changed", "both-changed"):
        local[A] += "-new"
    if case == "both-changed":
        local[B] += "-new"
    directory = root / (config["backend"] + "-" + env + "-" + case)
    directory.mkdir(mode=0o700)
    ledger = directory / "synced.json"
    salt = "c" * 32
    entries = {}
    for kind, group in config["targets"].items():
        for dest, mapping in group.items():
            for alias in mapping:
                if case == "missing-record" and kind == "github" and alias == "SECONDARY":
                    continue
                field = mapping[alias] if isinstance(mapping, dict) else alias
                key = "\0".join((config["project"], kind, dest, alias))
                scope = "other" if case == "other-env" and kind == "cloudflare" and alias == A else env
                fp = hashlib.sha256((salt + "\0" + old[field]).encode()).hexdigest()[:8]
                entries[key] = dict(fp=fp, at=WHEN, env=scope)
    # Don't send values or ledger metadata through the helper's stdin.
    for path, text in [(ledger, json.dumps(dict(entries=entries, salt=salt))),
                       (directory / "shipkey.json", json.dumps(config)),
                       (directory / (".env." + env), "".join(f"{k}={v}\n" for k, v in local.items()))]:
        path.write_text(text)
        path.chmod(0o600)
    return dict(**row, ledgerPath=str(ledger), local=local)


def combined(helper, row, mode, case, reference):
    ledger = Path(row["ledgerPath"])
    env = row["input"]["env"]
    root = ledger.parent
    before = {p.name: p.read_bytes() for p in root.iterdir()}
    result = subprocess.run([helper, "vault", "project-status", env, "--ledger", str(ledger),
                             "--compare", ".env." + env], input=json.dumps(row["input"]).encode(),
                            env={}, cwd=root, capture_output=True, timeout=10)
    assert before == {p.name: p.read_bytes() for p in root.iterdir()}
    data = json.loads(before["synced.json"])
    for hidden in (A, B, B.lower(), REPO, WORKER, "PRIMARY", "Test Vault", "Test Item", "CANARY",
                   str(root), data["salt"], *(e["fp"] for e in data["entries"].values())):
        assert hidden.encode() not in result.stdout + result.stderr
    report = json.loads(result.stdout)
    assert not any(report[k] for k in ("vaultAccessed", "remoteChecked", "sourceIdentityVerified",
                                       "valuesVerified", "changed"))
    assert report["localFileCompared"]
    assert report["allRequiredNamesMatched"] == (mode in ("full", "extra"))
    assert report["allRecordsFound"] == (case not in ("missing-record", "other-env"))
    affected = different = unknown = 0
    expected = []
    for dest, kind, keys in zip(report["destinations"], ("github", "cloudflare"), ((1, 2), (2, 1)), strict=True):
        states = []
        assert dest["target"] == kind and dest["destinationPosition"] == 1
        for i, (entry, field) in enumerate(zip(dest["entries"], keys, strict=True), 1):
            assert (entry["position"], entry["sourceFieldPosition"]) == (i, field)
            issues = []
            if mode == "no-vault":
                issues.append("source-unknown")
            elif (mode == "empty-vault" or (field == 1 and mode in ("wrong", "ambiguous"))
                  or (field == 2 and mode in ("absent", "both"))):
                issues.append("source-unmatched")
            if mode == "no-target" and kind == "cloudflare":
                issues.append("target-unknown")
            elif ((kind == "github" and mode in ("missing", "both") and i == 2)
                  or (kind == "cloudflare" and (mode == "empty-target" or (mode == "worker-case" and i == 1)))):
                issues.append("target-missing")
            record = "recorded"
            if kind == "github" and case == "missing-record" and i == 2:
                record = "no-record"
            if kind == "cloudflare" and case == "other-env" and i == 2:
                record = "other-environment"
            assert entry["record"] == record
            if record == "recorded":
                assert entry["syncedAt"] == WHEN
                changed = case == "both-changed" or (case == "changed" and field == 1)
                assert entry["localComparison"] == ("different" if changed else "same") + "-short-fingerprint"
                if changed:
                    issues.append("local-different")
                    different += 1
            else:
                issues.append(record)
                assert "syncedAt" not in entry and "localComparison" not in entry
                unknown += 1
            assert entry["issues"] == issues, (entry, issues)
            affected += bool(issues)
            # ShipKey folds Worker case too, accepts an extra provider when
            # the expected one exists, and treats absent lists as unknown.
            if "target-missing" in issues and mode != "worker-case":
                states.append("missing")
            elif "source-unmatched" in issues and mode != "ambiguous":
                states.append("unreadable")
            elif record != "recorded" or mode == "no-vault":
                states.append("unknown")
            else:
                states.append("stale" if "local-different" in issues else "in_sync")
        expected.append(states)
    assert report["attentionEntryCount"] == affected
    assert report["differentCount"] == different and report["uncomparedCount"] == unknown
    assert report["attentionRequired"] == bool(affected)
    assert result.returncode == int(bool(affected))
    problems = (mode in ("wrong","absent","both","no-vault","empty-vault")
                or any(state in ("stale", "missing", "unreadable") for states in expected for state in states))
    if reference is not None:
        assert reference["problems"] == problems
        assert reference["states"] == expected, (mode, case, reference["states"], expected)
    assert not problems or affected
    return bool(affected) != problems


def review_history(helper, cli, cases):
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder).resolve()
        rows = []
        for index, (row, mode) in enumerate(cases):
            group = root / str(index)
            group.mkdir(mode=0o700)
            for case in HISTORY:
                rows.append((history_case(group, row, case), mode, case))
        reference = upstream(*cli, [row for row, _, _ in rows]) if cli else [None] * len(rows)
        stricter = sum(bool(combined(helper, *case, ref)) for case, ref in zip(rows, reference, strict=True))
    assert len(rows) == 360 and stricter == 78
    print("Verified 360 combined project and sync reports at 1440 destination positions.")
    if cli:
        print("Compared with ShipKey buildStatus and hasProblems:", len(rows) - stricter,
              "matching decisions and", stricter, "stricter reports.")


if __name__ == "__main__":
    if os.geteuid() == 0 or not __debug__ or len(sys.argv) not in (2, 4):
        sys.exit("Run as a regular user with HELPER [BUN TRUSTED_SHIPKEY_CHECKOUT].")
    helper = Path(sys.argv[1]).resolve(strict=True)
    cases = [(sample(b, e, m), m) for b in ("1password", "bitwarden")
             for e in ("dev", "staging", "prod") for m in MODES]
    cli = [Path(a).resolve(strict=True) for a in sys.argv[2:]]
    reference = (upstream(*cli, [r for r, _ in cases])
                 if len(sys.argv) == 4 else [None] * len(cases))
    with tempfile.TemporaryDirectory() as folder:
        for (row, mode), result in zip(cases, reference, strict=True):
            verify(helper, Path(folder), row, mode, result)
    assert len(cases) == 72 and sum(m in STRICTER for _, m in cases) == 18
    if len(sys.argv) == 4:
        print("Compared ShipKey 5f0f7d6 buildStatus and hasProblems with 54 matching decisions and 18 stricter checks.")
    print("Verified 72 project reports across two vault backends, three environments and two targets.")
    review_history(helper, cli, cases)
