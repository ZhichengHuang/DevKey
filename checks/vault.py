"""Replay reference metadata captured from ShipKey 5f0f7d6. No login or CLI."""
import json
from pathlib import Path
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory


def review(helper, rows, backend, work):
    config = {
        "project": "example-devkey", "vault": "Demo Vault", "backend": backend,
        "providers": {name: {"fields": [field]} for name, field, _, _ in rows},
    }
    active = work / "shipkey.json"
    active.write_text(json.dumps(config))
    active.chmod(0o600)
    original = active.read_bytes()

    def call(action, env, ok=True):
        proc = subprocess.run(
            [helper, "vault", action, env], cwd=work, env={},
            stdin=subprocess.DEVNULL, capture_output=True, timeout=10,
        )
        assert (proc.returncode == 0) == ok
        for word in (b"DEMO_", b"example-devkey", b"op://", b"Demo Vault"):
            assert word not in proc.stdout + proc.stderr
        if ok:
            assert not proc.stderr
            result = json.loads(proc.stdout)
            assert result == {"backend": backend, "checked": action == "check",
                              "created": action == "refs", "vaultAccessed": False,
                              "fields": 52, "items": 52, "inlineReferences": backend == "1password"}
        else:
            assert not proc.stdout

    for env in ("dev", "test_2", "prod"):
        suffix = ".refs" if backend == "1password" else ".fields.json"
        path = work / (".devkey-" + env + suffix)
        call("plan", env)
        assert not path.exists()
        call("refs", env)
        call("check", env)
        assert stat.S_IMODE(path.stat().st_mode) == 0o600
        data = path.read_text()
        call("refs", env, ok=False)
        assert path.read_text() == data and active.read_bytes() == original
        if backend == "1password":
            pairs = [line.split("=", 1) for line in data.splitlines()]
            assert len(pairs) == len(rows)
            assert {key: json.loads(value) for key, value in pairs} == {
                field: op.replace("-dev/", f"-{env}/") for _, field, op, _ in rows
            }
        else:
            result = json.loads(data)
            assert result == {
                "version": 1, "backend": backend, "folder": "Demo Vault",
                "fields": sorted(
                    [{"item": name, "field": key, "customField": bw.replace("-dev.", f"-{env}.")}
                     for name, key, _, bw in rows], key=lambda row: row["field"]),
            }
        path.write_text(data.replace("example-devkey-", "wrong-"))
        call("check", env, ok=False)


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 2:
        sys.exit("Run python3 -I checks/vault.py /absolute/path/to/devkey")
    fixture = Path(__file__).with_name("fixtures") / "vault.tsv"
    rows = [s.split("\t") for s in fixture.read_text().splitlines()]
    assert len(rows) == 52
    for backend in ("1password", "bitwarden"):
        with TemporaryDirectory() as directory:
            review(Path(sys.argv[1]).resolve(strict=True), rows, backend, Path(directory))
    print("Verified 312 ShipKey vault field mappings, private file modes, drift and overwrite refusal.")
