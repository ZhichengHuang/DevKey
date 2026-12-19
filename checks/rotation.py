"""Check rotation scope and resumability using only disposable projects and names."""
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile

UPSTREAM = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
PRIMARY, OTHER, UNUSED = "CANARY_KEY", "CANARY_OTHER", "CANARY_UNUSED"


def cases():
    for backend in ("1password", "bitwarden"):
        for env in ("dev", "test_2", "prod"):
            for method in ("cloudflare", "manual"):
                ref = (f"op://Fixture Vault/Fixture Item/fixture-project-{env}/{PRIMARY}"
                       if backend == "1password" else PRIMARY)
                config = {
                    "project": "fixture-project", "vault": "Fixture Vault", "backend": backend,
                    "providers": {"Fixture (Item)": {"fields": [PRIMARY, OTHER, UNUSED]}},
                    "rotation": {PRIMARY: {"rotator": method}},
                    "targets": {
                        "github": {"fixture/second": {"ALIAS": PRIMARY, "COPY": ref, "B": OTHER},
                                   "fixture/first": [OTHER], "fixture/third": [OTHER, PRIMARY]},
                        "cloudflare": {"fixture-two": {"RENAMED": PRIMARY, "COPY": ref, "OTHER": OTHER},
                                       "fixture-one": [PRIMARY, OTHER]},
                    },
                }
                for field in (PRIMARY, OTHER, UNUSED):
                    yield config, env, field


def expected(config, env, field):
    result = {}
    for kind, group in config["targets"].items():
        for dest, mapping in group.items():
            if isinstance(mapping, list):
                if field in mapping:
                    result.setdefault(kind, {})[dest] = [field]
            else:
                ref = f'op://Fixture Vault/Fixture Item/fixture-project-{env}/{field}'
                selected = {k: v for k, v in mapping.items() if v in (ref, field)}
                if selected:
                    result.setdefault(kind, {})[dest] = selected
    return result


def original(bun, checkout, inputs):
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", UPSTREAM, "--",
                    "src", "packages", "package.json", "bun.lock"], cwd=checkout, check=True)
    code = """
import {targetsForField} from "./src/commands/rotate.ts";
const cases = await Bun.stdin.json();
console.log(JSON.stringify(cases.map(([config, env, field]) => targetsForField(config,field,env))));
"""
    with tempfile.TemporaryDirectory() as home:
        data = subprocess.check_output([bun, "--no-install", "--no-env-file", "-e", code],
                                       cwd=checkout, env={"HOME": home, "PATH": home},
                                       input=json.dumps(inputs).encode(), timeout=30)
    return json.loads(data)


def run(helper, root, case, picked):
    config, env, field = case
    active = root / "shipkey.json"
    active.write_text(json.dumps(config))
    active.chmod(0o600)
    initial = active.read_bytes()
    command = [helper, "vault", "rotation", env, field]
    if field != PRIMARY:
        command.append("--manual")

    def call(*args, rows=None, success=True):
        proc = subprocess.run(command + list(args), cwd=root, env={}, timeout=10,
                              input=b"" if rows is None else json.dumps(rows).encode(),
                              capture_output=True)
        assert proc.returncode == (0 if success else 1)
        assert not any(s in proc.stdout + proc.stderr for s in
                       (b"fixture", b"Fixture", b"CANARY", b"op://", b"ALIAS", b"RENAMED"))
        if not success:
            assert not proc.stdout
            return
        assert not proc.stderr
        report = json.loads(proc.stdout)
        assert not report["remoteChangedByDevKey"] and not report["valuesVerified"]
        return report

    plan = call()
    record = root / ".devkey-rotation.json"
    assert plan["next"] == ["start"] and not record.exists()
    targets = plan["targets"]
    expected_count = sum(len(group) for group in picked.values())
    assert len(targets) == expected_count
    positions = sum(len(names) for group in picked.values() for names in group.values())
    manual = field != PRIMARY or config["rotation"][field]["rotator"] == "manual"
    supported = (manual and config["backend"] == "1password" and 1 <= positions <= 8
                 and all(len(names) == len(set(map(str.upper, names)))
                         for names in picked.get("cloudflare", {}).values()))
    assert plan["syncLayout"] == dict(positions=positions, supported=supported)
    inventories = {}
    destinations = set()
    for target in targets:
        kind = target["kind"]
        group = config["targets"][kind]
        dest = sorted(group)[target["destinationPosition"] - 1]
        assert (kind, dest) not in destinations and target["step"] not in inventories
        destinations.add((kind, dest))
        full = group[dest]
        labels = full if isinstance(full, list) else sorted(full)
        matched = [labels[i - 1] for i in target["namePositions"]]
        assert sorted(matched) == sorted(picked[kind][dest])
        rows = ([{"name": n.lower()} for n in matched] if kind == "github" else
                [{"name": n, "type": "secret_text"} for n in matched])
        inventories[target["step"]] = rows
    if field != PRIMARY:
        return
    immediate = config["rotation"][field]["rotator"] == "cloudflare"
    assert plan["oldValueInvalidatedOnRoll"] is immediate
    start = call("start")
    run_id = start["run"]
    first = "rolled-and-saved" if immediate else "saved"
    assert start["next"] == [first]
    call("record", run_id, first)
    for step, rows in reversed(list(inventories.items())):
        before = record.read_bytes()
        call("record", run_id, step, rows=rows[:-1], success=False)
        call("record", run_id, "tested", success=False)
        assert record.read_bytes() == before
        resumed = call()
        assert step in resumed["next"]
        # Drop the successful reply, then read back from a fresh process.
        call("record", run_id, step, rows=rows)
        assert step in call()["recorded"]
        call("record", run_id, step, rows=rows, success=False)
    tested = call("record", run_id, "tested")
    assert tested["checklistComplete"] is immediate
    if not immediate:
        assert tested["next"] == ["retired"]
        assert call("record", run_id, "retired")["checklistComplete"]
    complete = record.read_bytes()
    assert call("archive", run_id)["archived"]
    saved = root / f".devkey-rotation-{run_id}.json"
    assert not record.exists() and saved.read_bytes() == complete
    assert stat.S_IMODE(saved.stat().st_mode) == 0o600
    assert active.read_bytes() == initial and call() == plan
    assert not any(v in complete for v in (b"CANARY", b"op://", b"fixture", b"ALIAS"))


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) not in (2, 4):
        sys.exit("Run as a regular user: python3 -I checks/rotation.py HELPER [BUN SHIPKEY_CHECKOUT]")
    paths = [Path(p).resolve(strict=True) for p in sys.argv[1:]]
    inputs = list(cases())
    outputs = [expected(*case) for case in inputs]
    if len(paths) == 3:
        assert original(paths[1], paths[2], inputs) == outputs
        print("Compared all 36 scopes directly with ShipKey 5f0f7d6 targetsForField.")
    assert len(outputs) == len(inputs) == 36
    for case, picked in zip(inputs, outputs):
        with tempfile.TemporaryDirectory() as directory:
            run(paths[0], Path(directory), case, picked)
    print("Verified 36 rotation scopes, 12 offline checklists, 48 incomplete inventories and safe archival.")
