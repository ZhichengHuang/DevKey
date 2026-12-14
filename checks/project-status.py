"""Compare name-only project reports with a pinned ShipKey using synthetic dependencies."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
ADAPTER = """
import {buildStatus, hasProblems} from "./src/commands/status.ts";
const results = [];
for (const {config, input} of JSON.parse(await Bun.stdin.text())) {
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
          return "SYNTHETIC";
      }
  };
  const report = await buildStatus({config, project, vault}, env, {
      backend, targets: {github: target("github"), cloudflare: target("cloudflare")},
      ledger: {get: () => undefined}, scanResult: {groups: []},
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


if __name__ == "__main__":
    if os.geteuid() == 0 or not __debug__ or len(sys.argv) not in (2, 4):
        sys.exit("Run as a regular user with HELPER [BUN TRUSTED_SHIPKEY_CHECKOUT].")
    helper = Path(sys.argv[1]).resolve(strict=True)
    cases = [(sample(b, e, m), m) for b in ("1password", "bitwarden")
             for e in ("dev", "staging", "prod") for m in MODES]
    reference = (upstream(*[Path(a).resolve(strict=True) for a in sys.argv[2:]], [r for r, _ in cases])
                 if len(sys.argv) == 4 else [None] * len(cases))
    with tempfile.TemporaryDirectory() as folder:
        for (row, mode), result in zip(cases, reference, strict=True):
            verify(helper, Path(folder), row, mode, result)
    assert len(cases) == 72 and sum(m in STRICTER for _, m in cases) == 18
    if len(sys.argv) == 4:
        print("Compared ShipKey 5f0f7d6 buildStatus and hasProblems with 54 matching decisions and 18 stricter checks.")
    print("Verified 72 project reports across two vault backends, three environments and two targets.")
