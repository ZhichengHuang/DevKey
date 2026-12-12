"""Exercise the real CLI in two disposable default preview homes, with no model turn."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def exercise(helper, pair, home, previous=None):
    codex = home / ".codex"
    codex.mkdir()
    config = codex / "config.toml"
    data = home / ".devkey"
    env = {"HOME": str(home), "CODEX_HOME": str(codex), "PATH": os.environ["PATH"]}

    def run(*args):
        return subprocess.check_output(
            [helper, *args], cwd=home, env=env, stdin=subprocess.DEVNULL, timeout=10
        )

    def verify(*, match, revoked=False):
        entry = subprocess.check_output(
            ["codex", "mcp", "get", "devkey", "--json"], cwd=home,
            env=env, stdin=subprocess.DEVNULL, timeout=15,
        )
        assert json.loads(entry)["transport"]["env"] is None
        before = config.read_bytes(), (data / "audit.jsonl").read_bytes()
        result = subprocess.run(
            [helper, "codex-check"], env=env, cwd=home,
            input=entry, capture_output=True, timeout=10
        )
        assert before == (config.read_bytes(), (data / "audit.jsonl").read_bytes())
        assert not json.loads(run("status"))["grants"]
        assert (result.returncode == 0) == (match and not revoked)
        if match:
            assert json.loads(result.stdout) == {
                "profileMatched": True, "preview": True, "stopped": revoked,
                "phoneRevoked": revoked, "recoveryRequired": False,
            }
        else:
            assert not result.stdout
        assert str(home).encode() not in result.stderr
        assert str(helper).encode() not in result.stderr

    run("init", "SameProject", pair)
    with subprocess.Popen([helper, "serve"], cwd=home, env=env,
                          stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL) as server:
        try:
            deadline = time.monotonic() + 10
            while not (data / "control.sock").is_socket():
                assert time.monotonic() < deadline and server.poll() is None
                time.sleep(0.02)
            profile = run("codex-config")
            assert b"DEVKEY_HOME" not in profile
            if previous is not None:
                assert previous != profile
                config.write_bytes(previous)
                verify(match=False)
            for extra in [b'enabled = false', b'disabled_tools = ["mac_finish"]']:
                config.write_bytes(profile + extra + b"\n")
                verify(match=False)
            config.write_bytes(profile)
            verify(match=True)
            run("revoke-phone", json.loads(run("status"))["phoneId"])
            verify(match=True, revoked=True)
            return profile
        finally:
            server.terminate()
            try:
                assert server.wait(timeout=10) == 0
            except subprocess.TimeoutExpired:
                server.kill()
                raise


if __name__ == "__main__":
    os.umask(0o077)
    helper = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory(dir="/tmp") as first, tempfile.TemporaryDirectory(dir="/tmp") as second:
        profile = exercise(helper, sys.argv[2], Path(first))
        exercise(helper, sys.argv[2], Path(second), profile)
    print("Verified default Codex homes, cross-profile rejection, tool filters and revoked phone diagnostics.")
