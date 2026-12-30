"""Exercise local status in isolated, unprivileged Linux previews only."""
import json
import os
from pathlib import Path
import re
import resource
import signal
import subprocess
import sys
import tempfile
import time


def no_file_growth():
    # Only the child server is restricted. Its identity and lock already exist.
    # Keep the hard limit so the parent can simulate space becoming available.
    signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
    resource.setrlimit(resource.RLIMIT_FSIZE, (0, resource.getrlimit(resource.RLIMIT_FSIZE)[1]))


def check(helper, pair, home):
    env = {"HOME": str(home), "DEVKEY_HOME": str(home / 'Preview "A"')}
    root = Path(env["DEVKEY_HOME"])
    pending = root / "pending-network.json"
    audit = root / "audit.jsonl"

    def run(*args):
        return subprocess.check_output(
            [helper, *args], env=env, cwd=home, stdin=subprocess.DEVNULL, timeout=10
        )

    profile = None

    def check_binding(stopped):
        nonlocal profile
        current = run("codex-config").decode()
        if profile is None:
            profile = current
        # Runtime state (including stop and startup recovery) must not
        # change the configured ceiling or authorize any extra action.
        assert profile == current
        match = re.search(r'^args = \["mcp-bound", "([a-f0-9]{64})"\]$', current, re.M)
        assert match
        pin = match.group(1)
        assert current == (
            "[mcp_servers.devkey]\n"
            f"command = {json.dumps(str(helper), ensure_ascii=False)}\n"
            f'args = ["mcp-bound", "{pin}"]\n'
            "startup_timeout_sec = 10\ntool_timeout_sec = 60\n"
            f"env = {{ DEVKEY_HOME = {json.dumps(str(root))} }}\n"
        )
        request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "get_deployment", "arguments": {}
        }}
        response = subprocess.check_output(
            [helper, "mcp-bound", pin], env=env, cwd=home, timeout=10,
            input=(json.dumps(request) + "\n").encode()
        )
        assert pin.encode() not in response
        result = json.loads(response)["result"]
        deployment = result["structuredContent"]
        assert deployment == json.loads(result["content"][0]["text"])
        assert deployment["bindingChecked"] is True and deployment["preview"] is True
        assert deployment["name"] == "Example" and deployment["stopped"] is stopped
        assert "recoveryVerifyRecorded" not in deployment and "recoveryVerifyOnly" not in deployment
        assert "startupRecovery" not in deployment

    def check_startup(state):
        config = run("codex-startup-config").decode()
        assert config.startswith("[mcp_servers.devkey_startup]\n")
        match = re.search(r'^args = \["mcp-startup", "([a-f0-9]{64})"\]$', config, re.M)
        assert match
        request = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "get_startup_recovery", "arguments": {}
        }}
        response = subprocess.check_output(
            [helper, "mcp-startup", match.group(1)], env=env, cwd=home, timeout=10,
            input=(json.dumps(request) + "\n").encode()
        )
        result = json.loads(response)["result"]
        assert result["isError"] is False
        assert result["structuredContent"] == json.loads(result["content"][0]["text"]) == {
            "preview": True, "startupRecovery": state["startupRecovery"],
            "stopped": state["stopped"], "recoveryRequired": state["recoveryRequired"],
            "networkPending": state["pendingNetwork"] is not None,
            "requestMatched": False, "currentSettingsChecked": False, "resumeAllowed": False
        }

    def check_baseline(state, matched):
        config = run("codex-baseline-config").decode()
        assert config.startswith("[mcp_servers.devkey_baseline]\n")
        match = re.search(r'^args = \["mcp-baseline", "([a-f0-9]{64})"\]$', config, re.M)
        assert match
        tool = "check_startup_baseline"
        calls = [(tool, {"target": "private"}), ("mac_perform", {}),
                 ("get_startup_recovery", {}), (tool, {})]
        frames = "".join(json.dumps({"jsonrpc": "2.0", "id": i, "method": "tools/call",
                         "params": {"name": name, "arguments": args}}) + "\n"
                         for i, (name, args) in enumerate(calls))
        data = subprocess.check_output(
            [helper, "mcp-baseline", match.group(1)], env=env, cwd=home, timeout=10,
            input=frames.encode()
        )
        assert b"private" not in data
        replies = [json.loads(line)["result"] for line in data.splitlines()]
        assert [item["isError"] for item in replies] == [True, True, True, False]
        readiness = None
        if matched:
            readiness = ("recovery_required" if state["recoveryRequired"] else
                         "stopped" if state["stopped"] else "ready")
        result = replies[-1]
        assert result["structuredContent"] == json.loads(result["content"][0]["text"]) == {
            "preview": True, "startupRecovery": state["startupRecovery"],
            "stopped": state["stopped"], "recoveryRequired": state["recoveryRequired"],
            "networkPending": state["pendingNetwork"] is not None,
            "targetMatched": matched, "readiness": readiness, "requestMatched": False,
            "currentSettingsChecked": readiness == "ready", "resumeAllowed": False
        }

    def inspect(target=None, *, fail_log=False, fail_marker=False, configured=None):
        nonlocal profile
        if configured is not None:
            profile = None
            (root / "network.json").write_text(json.dumps([configured]))
        matched = configured is not None and configured == target
        if target:
            with pending.open("x") as file:
                # When the marker exists, cleanup needs no write even if audit fails.
                json.dump({"verifyOnly": target} if fail_log else target, file)
        before = audit.read_bytes() if audit.exists() else b""
        with subprocess.Popen(
            [helper, "serve"], env=env, cwd=home, stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, preexec_fn=no_file_growth if fail_log or fail_marker else None
        ) as service:
            try:
                deadline = time.monotonic() + 10
                while not (root / "control.sock").is_socket():
                    assert service.poll() is None and time.monotonic() < deadline
                    time.sleep(0.02)
                state = json.loads(run("status"))
                check_startup(state)
                check_baseline(state, matched)
                if fail_marker:
                    assert state["stopped"] is True and state["grants"] == []
                    assert state["recoveryRequired"] is True and state["recoveryVerifyOnly"] is True
                    assert state["recoveryVerifyRecorded"] is False
                    assert state["pendingNetwork"] == target
                    report = state["startupRecovery"]
                    assert report["event"] == "recovery_required" and report["preview"] is True
                    assert report["auditRecorded"] is False and audit.read_bytes() == before
                    retry = subprocess.run([helper, "stop"], env=env, cwd=home, capture_output=True,
                                           stdin=subprocess.DEVNULL, timeout=10)
                    assert retry.returncode > 0 and json.loads(retry.stdout)["recoveryVerifyOnly"] is True
                    assert json.loads(retry.stdout)["recoveryVerifyRecorded"] is False
                    assert json.loads(pending.read_bytes()) == target
                    assert not list(root.glob("*.tmp"))
                    resource.prlimit(service.pid, resource.RLIMIT_FSIZE, resource.getrlimit(resource.RLIMIT_FSIZE))
                    stopped = json.loads(run("stop"))
                    assert stopped["stopped"] is True and stopped["startupRecovery"] == report
                    assert stopped["recoveryRequired"] is False and stopped["recoveryVerifyOnly"] is False
                    assert stopped["recoveryVerifyRecorded"] is None
                    assert stopped["pendingNetwork"] is None and not pending.exists()
                    check_binding(True)
                    check_startup(stopped)
                    check_baseline(stopped, matched)
                    return
                assert state["stopped"] is False and state["grants"] == []
                assert state["recoveryVerifyOnly"] is False
                assert state["recoveryVerifyRecorded"] is None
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
                checks = json.loads(run("check-network"))["checks"]
                assert checks == ([] if configured is None else [{"target": configured, "readiness": "ready"}])
                check_binding(False)
                stopped = json.loads(run("stop"))
                assert stopped["stopped"] is True and stopped["startupRecovery"] == report
                assert json.loads(run("status"))["startupRecovery"] == report
                check_binding(True)
                check_baseline(stopped, matched)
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
        inspect(target, fail_marker=True)
        inspect()

    # A valid replacement of the same kind must not become the old target.
    for target in targets:
        inspect(target, configured=target)
        changed = dict(target)
        if "port" in changed:
            changed["port"] += 1
        elif "service" in changed:
            changed["service"] = "Ethernet"
        else:
            changed["uuid"] = "00000000-0000-4000-8000-000000000002"
        inspect(target, configured=changed)
    inspect(targets[0], configured=targets[0], fail_marker=True)
    inspect(targets[0], configured=targets[0], fail_log=True)
    print("Verified startup baseline for five exact targets, policy drift, failed recovery and missing audit.")


if __name__ == "__main__":
    os.umask(0o077)
    with tempfile.TemporaryDirectory(dir="/tmp") as directory:
        check(Path(sys.argv[1]).resolve(), sys.argv[2], Path(directory))
    print("Verified stable Codex binding across recovery, failed audit, stop and clean restart.")
    print("Verified five local startup reports, failed audit appends, stop and clean restart.")
