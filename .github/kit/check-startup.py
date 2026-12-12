"""Exercise local status in isolated, unprivileged Linux previews only."""
import json
import os
from pathlib import Path
import resource
import signal
import subprocess
import sys
import tempfile
import time


def no_file_growth():
    # Only the child server is restricted. Its identity and lock already exist.
    # An append to audit.jsonl must fail, but the journal can still be removed.
    signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
    resource.setrlimit(resource.RLIMIT_FSIZE, (0, 0))


def check(helper, pair, home):
    env = {"HOME": str(home), "DEVKEY_HOME": str(home / "preview")}
    root = Path(env["DEVKEY_HOME"])
    pending = root / "pending-network.json"
    audit = root / "audit.jsonl"

    def run(*args):
        return subprocess.check_output(
            [helper, *args], env=env, cwd=home, stdin=subprocess.DEVNULL, timeout=10
        )

    def inspect(target=None, *, fail_log=False):
        if target:
            with pending.open("x") as file:
                json.dump(target, file)
        before = audit.read_bytes() if audit.exists() else b""
        with subprocess.Popen(
            [helper, "serve"], env=env, cwd=home, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, preexec_fn=no_file_growth if fail_log else None
        ) as service:
            try:
                deadline = time.monotonic() + 10
                while not (root / "control.sock").is_socket():
                    assert service.poll() is None and time.monotonic() < deadline
                    time.sleep(0.02)
                state = json.loads(run("status"))
                assert state["stopped"] is False and state["grants"] == []
                assert state["recoveryRequired"] is False and state["pendingNetwork"] is None
                assert not pending.exists()
                report = state["startupRecovery"]
                if target:
                    assert type(report["at"]) is int and report["at"] > 0
                    assert report == {
                        "event": "network_baseline_confirmed", "operation": "network." + target["kind"],
                        "at": report["at"], "auditRecorded": not fail_log, "preview": True
                    }
                    delta = audit.read_bytes()[len(before):]
                    if fail_log:
                        assert audit.read_bytes() == before
                    else:
                        assert json.loads(delta) == {"id": "-", "event": report["event"], "at": report["at"]}
                else:
                    assert report is None
                assert json.loads(run("check-network"))["checks"] == []
                stopped = json.loads(run("stop"))
                assert stopped["stopped"] is True and stopped["startupRecovery"] == report
                assert json.loads(run("status"))["startupRecovery"] == report
            finally:
                service.terminate()
                try:
                    service.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    service.kill()
                    raise
            assert service.returncode == 0

    run("init", "Example", pair)
    inspect()
    targets = json.loads(Path("devkey/macos/network.example.json").read_text())
    assert sorted(t["kind"] for t in targets) == ["dns", "http", "https", "socks", "vpn"]
    for target in targets:
        inspect(target)
        inspect(target, fail_log=True)
        inspect()


if __name__ == "__main__":
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir="/tmp") as directory:
        check(Path(sys.argv[1]).resolve(), sys.argv[2], Path(directory))
    print("Verified five local startup reports, failed audit appends, stop and clean restart.")
