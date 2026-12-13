"""Replay synthetic ShipKey status cases in a disposable, offline Git worktree."""
import itertools
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def check(root, helper):
    repo = root / "worktree"
    repo.mkdir()
    env = {"HOME": str(root), "PATH": "/usr/bin:/bin", "GIT_CONFIG_NOSYSTEM": "1"}

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=repo, env=env, timeout=10)

    git("init", "-q")
    paths, ignored, tracked, expected = [], [], [], []
    values = ["", "op://vault/item/field", "CANARY_VALUE", "8080", "op://bad"]
    states = ["tracked", "not_ignored", "ignored"]
    for base, template, state, value in itertools.product(
            (".env", ".dev.vars"), (False, True), states, values):
        index = len(paths) + 1
        name = base + (".example" if template else "")
        path = f"case {index:02d}/{name}"
        paths.append(path)
        (repo / path).parent.mkdir()
        (repo / path).write_text(f"CANARY_KEY={value}\n")
        if state == "tracked":
            tracked.append(path)
        if state != "not_ignored":
            ignored.append("/" + path)
        exposed = not template and state != "ignored" and value in values[2:]
        expected.append(dict(fileIndex=index, state=state, exposedLiteral=exposed))

    git("add", "--", *tracked)
    (repo / ".gitignore").write_text("\n".join(ignored) + "\n")
    before = (repo / ".git/index").read_bytes()
    runner = Path(__file__).resolve().parents[1] / "devkey/check-git.sh"
    cmd = ["bash", str(runner), str(helper)]
    result = subprocess.run(cmd, cwd=repo, env=env, capture_output=True, timeout=20, check=True)
    assert not result.stderr and all(key not in result.stdout for key in [b"CANARY", b"case ", b"op://", b".env"])
    report = json.loads(result.stdout)
    assert not report["checkPassed"] and len(report["envFiles"]) == len(expected) == 60
    assert report["git"] == dict(sourceVerified=False, unmatchedPaths=0, exposedFiles=12, files=expected)
    strict = subprocess.run(cmd + ["--check"], cwd=repo, env=env, capture_output=True, timeout=20)
    assert strict.returncode == 1 and strict.stdout == result.stdout and b"CANARY" not in strict.stderr
    assert (repo / ".git/index").read_bytes() == before
    assert not (repo / "shipkey.draft.json").exists()
    return repo, paths, expected


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 2:
        raise SystemExit("Run as a regular user with assertions enabled and pass the helper path.")
    with tempfile.TemporaryDirectory() as directory:
        check(Path(directory), Path(sys.argv[1]).resolve(strict=True))
    print("Verified 60 Git exposure cases, path redaction, strict checks and unchanged index.")
