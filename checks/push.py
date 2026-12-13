"""Offline source precedence checks, optionally compare with a trusted ShipKey checkout."""
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
UPSTREAM = """
import {collectPushEntries} from "./src/commands/push.ts";
const cases = JSON.parse(await Bun.stdin.text());
console.log(JSON.stringify(cases.map(({config, env, files}) => {
    const {entries, references, warnings} = collectPushEntries({groups:[{files}]}, env, config);
    return {
        entries: entries.map(x => [x.key, x.source, x.provider]),
        references: references.map(x => [x.key, x.source]),
        warnings: warnings.length
    };
})));
"""
KEY = "DEMO_SECRET"
ITEM = "Test Service"
ALIASES = {"dev": "development", "prod": "production", "staging": "staging"}
NEW = "SYNTHETIC_NEW"
OLD = "SYNTHETIC_OLD"


def examples():
    for backend in ("1password", "bitwarden"):
        config = dict(project="demo", vault="Demo Vault", backend=backend,
                      providers={ITEM: dict(fields=[KEY, "NOT_SELECTED"])})
        for env, tag in ALIASES.items():
            other = "development" if env != "dev" else "production"
            ref = f"op://Demo Vault/{ITEM}/demo-{env}/{KEY}"
            for prefix, alt in ((".env", ".dev.vars"), (".dev.vars", ".env")):
                shared = prefix + ".local"
                specific = f"{prefix}.{tag}.local"
                second = f"{alt}.{env}"
                rows = [
                    ([(shared, OLD), (specific, NEW)], specific, "literal"),
                    ([(shared, OLD), (specific, "")], shared, "literal"),
                    ([(shared, OLD), (alt, NEW), (specific, NEW)], specific, "literal"),
                    ([(specific, NEW), (second, NEW)], None, "equal"),
                    ([(specific, NEW), (second, OLD)], None, "conflict"),
                ]
                if backend == "1password":
                    rows.extend([
                        ([(shared, OLD), (specific, ref)], specific, "reference"),
                        ([(shared, ref), (specific, NEW)], specific, "literal"),
                        ([(specific, NEW), (second, ref)], None, "mixed"),
                    ])
                for sources, winner, mode in rows:
                    for reverse in (False, True):
                        pairs = sources[::-1] if reverse else sources
                        files = [dict(path=path, isTemplate=False, vars=[dict(key=KEY, value=value)])
                                 for path, value in pairs]
                        files.append(dict(path=f"{prefix}.{other}.local", isTemplate=False,
                                          vars=[dict(key=KEY, value=OLD)]))
                        files.append(dict(path=alt + ".example", isTemplate=True, vars=[dict(key=KEY, value=OLD)]))
                        case = dict(config=config, env=env, files=files)
                        yield case, mode, winner or pairs[-1][0], ref


def upstream(bun, checkout, cases):
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", REVISION, "--",
                    "packages", "src", "package.json", "bun.lock"], cwd=checkout, check=True)
    with tempfile.TemporaryDirectory() as home:
        raw = subprocess.check_output([bun, "--no-env-file", "--no-install", "-e", UPSTREAM],
                                      cwd=checkout, env=dict(PATH=home, HOME=home),
                                      input=json.dumps([row[0] for row in cases]).encode(), timeout=60)
    return json.loads(raw)


def check(helper, project, case, mode, winner, ref, original):
    config = case["config"]
    env = case["env"]
    files = case["files"]
    names = [f["path"] for f in files]
    (project / "shipkey.json").write_text(json.dumps(config))
    before = {}
    for file in files[:-2]:
        # Absent templates and other environments must never be opened.
        path = project / file["path"]
        before[path] = f'# NOT_COPIED\nexport {KEY}="{file["vars"][0]["value"]}"\n'
        path.write_text(before[path])
        path.chmod(0o600)
    blocked = mode in ("conflict", "mixed")
    if original is not None:
        if mode == "reference":
            assert original["references"] == [[KEY, winner]] and not original["entries"]
        else:
            source = next(f["path"] for f in files if f["vars"][0]["value"] == NEW) if mode == "mixed" else winner
            assert original["entries"] == [[KEY, source, ITEM]] and not original["references"]
        if mode == "conflict":
            assert original["warnings"] == 1

    def invoke(action):
        proc = subprocess.run([helper, "vault", action, env, *names], cwd=project, env={},
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
        assert proc.returncode == (1 if blocked else 0)
        for token in [KEY, ITEM, "SYNTHETIC", "op://", *names]:
            assert token.encode() not in proc.stdout + proc.stderr
        result = json.loads(proc.stdout)
        assert not result["vaultAccessed"] and not result["valuesVerified"]
        assert not result["sourceFilesWritten"] and result["ready"] != blocked
        assert result["templateFiles"] == [len(names)]
        assert result["otherEnvironmentFiles"] == [len(names)-1]
        return result

    first = invoke("push-plan")
    assert not first["created"] and not first["checked"]
    assert len(list(project.iterdir())) == len(before)+1
    staged = invoke("push-stage")
    assert staged["created"] != blocked
    if blocked:
        assert len(staged["conflicts"]) == 1 and len(staged["conflicts"][0]) == 2
        assert len(list(project.iterdir())) == len(before)+1
    else:
        source = "referenceSources" if mode == "reference" else "literalSources"
        assert staged[source] == [dict(file=names.index(winner)+1, line=2)]
        assert staged["selected"] == 1 and staged["omitted"] == 1
        assert invoke("push-check")["checked"]
        op = config["backend"] == "1password"
        output = project / (f".devkey-{env}.push.refs" if op else f".devkey-{env}.push.fields.json")
        assert stat.S_IMODE(output.stat().st_mode) == 0o600
        content = output.read_text()
        assert all(x not in content for x in ["NOT_SELECTED", "SYNTHETIC", "NOT_COPIED"])
        if op:
            assert content == f'{KEY}="{ref}"\n'
        else:
            assert json.loads(content)["fields"] == [dict(field=KEY, item=ITEM, customField=f"demo-{env}.{KEY}")]
    for path, expected in before.items():
        assert path.read_text() == expected
    return blocked


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) not in (2, 4):
        sys.exit("Run as a regular user: python3 -I checks/push.py HELPER [BUN SHIPKEY_CHECKOUT]")
    helper, *extra = [Path(x).resolve(strict=True) for x in sys.argv[1:]]
    cases = list(examples())
    expected = upstream(*extra, cases) if extra else [None]*len(cases)
    blocked = 0
    for data, original in zip(cases, expected, strict=True):
        with tempfile.TemporaryDirectory() as folder:
            blocked += check(helper, Path(folder), *data, original)
    assert len(cases) == 156 and blocked == 36
    if extra:
        print("Compared 156 source selections directly with ShipKey 5f0f7d6 collectPushEntries.")
    print("Verified 120 private push mappings and 36 conflict refusals without changing source files.")
