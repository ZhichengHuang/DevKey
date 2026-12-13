"""Exercise only isolated preview services with disposable phone public keys."""
import base64
import json
import os
from pathlib import Path
import re
import runpy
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
        states.append(expected)

    check("missing")
    assert not folder.exists() and not service.exists()
    folder.mkdir(mode=0o700)
    assert call("init", "Doctor", keys).returncode == 0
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
    assert len(states) == 22 and states.count("matched") == 3


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 2:
        sys.exit("Run as a regular user: python3 -I checks/codex-doctor.py HELPER")
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="dk-doctor-") as folder:
        verify(Path(sys.argv[1]).resolve(strict=True), Path(folder))
    print("Verified 22 Codex doctor cases with isolated profiles, no request, no config writes and no private output.")
