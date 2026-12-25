"""Exercise only isolated preview services with disposable phone public keys."""
import base64
import json
import os
from pathlib import Path
import re
import runpy
import socket
import subprocess
import sys
import tempfile
import time


def verify(helper, home):
    public_point = runpy.run_path(str(Path(__file__).resolve().parents[1] /
                                      ".github/kit/check-policy.py"))["public_point"]
    keys = ".".join(base64.b64encode(public_point()).decode() for _ in range(2))
    folder = home / ".codex"
    default = folder / "config.toml"
    alternate = home / "another profile"
    path = alternate / "config.toml"
    alternate.mkdir(mode=0o700)
    local = dict(HOME=str(home))
    custom = dict(local, CODEX_HOME=str(alternate))
    service = home / ".devkey"
    states = []

    def call(*args, environment=local):
        return subprocess.run([helper, *args], cwd=home, env=environment,
                              capture_output=True, stdin=subprocess.DEVNULL, timeout=20)

    script = (b"sudo /usr/sbin/networksetup -setsecurewebproxystate Wi-Fi on\n" * 4
              + b"""networksetup -setsecurewebproxystate Wi-Fi off
networksetup -setdnsservers Wi-Fi 127.0.0.1
networksetup -setdnsservers Wi-Fi Empty
networksetup -setwebproxystate Ethernet on
networksetup -setwebproxystate Wi-Fi off
sudo scutil --nc start 00000000-0000-4000-8000-000000000001
sudo foo CANARY
sudo networksetup -setwebproxystate "$CANARY" on
""")

    def plan(expected, environment, *flags, data=script):
        result = subprocess.run([helper, "plan-script", *flags], input=data,
                                cwd=home, env=environment, capture_output=True, timeout=40)
        for private in [str(home).encode(), b"Doctor", b"CANARY", b"Wi-Fi", b"Ethernet", b"00000000-"]:
            assert private not in result.stdout + result.stderr
        if expected != "matched":
            assert result.returncode != 0 and not result.stdout, expected
            return
        assert result.returncode == 0, result.stderr
        report = json.loads(result.stdout)
        assert report["scope"] == "scriptPlan" and report["source"] == "userToml"
        assert report["bindingChecked"] is True and report["preview"] is True
        assert report["approvalGranted"] is False and report["executionAllowed"] is False
        assert report["networkCheckRequested"] is bool(flags)
        assert report["findings"][7]["comparison"] == "noMatch"
        assert report["findings"][8]["kind"] == "restoreOnly"
        assert all(f["kind"] == "sudoReview" for f in report["findings"][10:])
        groups = report["groups"]
        assert [(g["operation"], g["candidateLines"], g["restoreLines"],
                 g["comparison"], g["lineCountExceedsMaxUses"]) for g in groups] == [
            ("network.https", [1, 2, 3, 4], [5], "serviceOnly", True),
            ("network.dns", [6], [7], "sameTarget", False),
            ("network.vpn", [10], [], "sameTarget", False)]
        for group in groups:
            assert group["policy"]["effect"] == "simulation"
            assert group["readiness"] == ("ready" if flags else None)
        assert [g["next"] for g in groups] == (
            ["verifyProxy", "verifyTarget", "verifyTarget"] if flags else ["checkNetworkFirst"] * 3)

    def check(expected, environment=local):
        def snapshot():
            return [(p.name, p.is_symlink(), p.stat().st_mode, p.read_bytes())
                    for p in (default, path) if p.exists()]
        before = snapshot()
        output = call("codex-doctor", environment=environment)
        assert before == snapshot()
        assert output.returncode == (0 if expected == "matched" else 1)
        assert b"CANARY" not in output.stdout + output.stderr
        assert str(home).encode() not in output.stdout + output.stderr
        assert json.loads(output.stdout) == dict(version=1, source="userToml", preview=True, status=expected)
        plan(expected, environment, "--check-network")
        if expected == "matched":
            plan(expected, environment)
        assert before == snapshot()
        states.append(expected)

    check("missing")
    assert not folder.exists() and not service.exists()
    folder.mkdir(mode=0o700)
    assert call("init", "Doctor", keys).returncode == 0
    assert call("preview-network-examples").returncode == 0
    daemon = subprocess.Popen([helper, "serve"], cwd=home, env=local, stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 10
        while not (service / "control.sock").exists():
            assert daemon.poll() is None and time.monotonic() < deadline
            time.sleep(0.05)
        config = call("codex-config")
        assert config.returncode == 0
        profile = config.stdout.decode()
        pin = re.search(r'"mcp-bound", "([0-9a-f]{64})"', profile).group(1)
        audit = service / "audit.jsonl"
        before_audit = audit.read_bytes() if audit.exists() else b""
        default.write_text("[other]\nsecret='CANARY'\n" + profile)
        default.chmod(0o600)
        check("matched")
        plan("rejected", local, "--execute")
        plan("rejected", local, "--check-network", "--check-network")
        plan("rejected", local, data=b"sudo CANARY\0")
        check("missing", custom)
        for data, expected in [
            (profile + "enabled=true\n", "matched"),
            (profile + "enabled=false\n", "disabled"),
            (profile.replace("mcp-bound", "mcp"), "unbound"),
            (profile.replace('["mcp-bound"', '["--system", "mcp-bound"'), "modeMismatch"),
            (profile.replace(str(helper), "/CANARY"), "helperMismatch"),
            (profile.replace(pin, "f"*64), "bindingChanged"),
            (profile + 'disabled_tools=["mac_finish"]', "optionsMismatch"),
            (profile + 'env={EXTRA="CANARY"}', "optionsMismatch"),
            (profile.replace("= 60", "= 10"), "optionsMismatch"),
            (profile + 'command="CANARY"', "invalidToml"),
            ("[mcp_servers.other]\ncommand='CANARY'\n", "missing"),
            ("#" + "X"*262144, "unsafe"),
        ]:
            path.write_text(data)
            path.chmod(0o600)
            check(expected, custom)
        path.unlink()
        path.symlink_to(default)
        check("unsafe", custom)
        path.unlink()
        path.write_text(profile)
        path.chmod(0o666)
        check("unsafe", custom)
        path.chmod(0o600)
        check("unreadable", dict(local, CODEX_HOME="relative"))
        check("matched")
        assert before_audit == (audit.read_bytes() if audit.exists() else b"")
        report = json.loads(call("status").stdout)
        assert not report["grants"] and report["pendingNetwork"] is None
        # Capture disposable, public preview metadata for a strict socket replay.
        def tool(name, **args):
            return dict(kind="tool", name=name, args=args)

        endpoint = str(service / "control.sock")
        with socket.socket(socket.AF_UNIX) as peer:
            peer.settimeout(5)
            peer.connect(endpoint)
            with peer.makefile("rb") as reader:
                def capture(request):
                    peer.sendall(json.dumps(request).encode() + b"\n")
                    return request, json.loads(reader.readline())["result"]

                binding = capture({"kind": "codex-binding"})
                health = capture(tool("get_deployment"))
                listing = capture(tool("mac_list_operations"))
                targets = {entry["operation"]: entry["resource"] for entry in listing[1]["network"]}
                probes = [capture(tool("mac_check_network", operation=op, resource=targets[op]))
                          for op in ["network.https", "network.dns", "network.vpn"]]
        assert call("stop").returncode == 0
        check("stopped")
        assert call("revoke-phone", report["phoneId"]).returncode == 0
        check("phoneRevoked")
    finally:
        daemon.terminate()
        try:
            daemon.wait(timeout=5)
        except subprocess.TimeoutExpired:
            daemon.kill()
            daemon.wait()
    check("serviceUnavailable")
    # Require one connection, an exact request sequence, and a final recheck.
    # Only the service's public targets are accepted, never script arguments.
    Path(endpoint).unlink(missing_ok=True)
    with socket.socket(socket.AF_UNIX) as server:
        server.bind(endpoint)
        server.listen(1)
        server.settimeout(5)

        def replay(scenario):
            probe = scenario != "offlineTargets"
            args = [helper, "plan-script"] + (["--check-network"] if probe else [])
            frames = [binding, health, listing] + (probes if probe else []) + [binding, health]
            with subprocess.Popen(args, cwd=home, env=local, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
                child.stdin.write(script)
                child.stdin.close()
                conn, _ = server.accept()
                with conn, conn.makefile("rb") as reader:
                    conn.settimeout(5)
                    for index, (request, response) in enumerate(frames):
                        assert json.loads(reader.readline()) == request
                        if index == 3 and scenario == "wrongTarget":
                            response = dict(response, resource="CANARY")
                        if index == 3 and scenario == "busy":
                            response = dict(response, readiness="busy")
                        if index == 3 and scenario == "badReadiness":
                            response = dict(response, readiness="CANARY")
                        if index == len(frames)-1 and scenario == "stopped":
                            response = dict(response, stopped=True)
                        if index == len(frames)-1 and scenario == "changed":
                            default.write_text(profile)
                        conn.sendall(json.dumps(dict(result=response)).encode() + b"\n")
                        if index == 3 and scenario in ("wrongTarget", "badReadiness"):
                            break
                    assert not reader.read(1)
                out, err = child.stdout.read(), child.stderr.read()
                child.wait(timeout=5)
                if scenario in ("offlineTargets", "busy"):
                    assert child.returncode == 0 and not err
                    group = json.loads(out)["groups"][0]
                    assert group["next"] == ("stopAndReview" if probe else "checkNetworkFirst")
                else:
                    assert child.returncode != 0 and not out and b"CANARY" not in err

        for scenario in ("offlineTargets", "busy", "wrongTarget", "badReadiness", "stopped", "changed"):
            replay(scenario)
    assert len(states) == 22 and states.count("matched") == 3


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 2:
        sys.exit("Run as a regular user: python3 -I checks/codex-doctor.py HELPER")
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="dk-doctor-") as folder:
        verify(Path(sys.argv[1]).resolve(strict=True), Path(folder))
    print("Verified script plans across 22 profiles and 6 socket replays with exact request checks.")
    print("Verified 22 Codex doctor cases with isolated profiles, no request, no config writes and no private output.")
