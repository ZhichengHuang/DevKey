"""Check the unpacked connector with private synthetic plans. No login or network."""
import base64
import json
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile

tools = Path(sys.argv[1]).resolve()
secret = base64.b64encode(bytes([0xfb] * 32)).decode()
account = "0123456789abcdef" * 2
sentinel = "synthetic-secret-do-not-log"
uuid = "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2"
other = "b1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2"
checks = 0


def call(program, *args, ok=True, report=False):
    global checks
    result = subprocess.run([program, *args], stdin=subprocess.DEVNULL, capture_output=True, timeout=10,
                            env={"HOME": str(root), "PATH": "/usr/bin:/bin", "TUNNEL_TOKEN": secret})
    assert (result.returncode == 0) == ok, (args[0], result.returncode, result.stderr[:120])
    raw = result.stdout + result.stderr
    for private in [str(root), secret, account, sentinel, uuid, other, "example.org"]:
        assert private.encode() not in raw
    if report:
        assert result.returncode == (0 if ok else 1)
        assert not result.stderr and result.stdout.count(b"\n") == 1
    elif not ok:
        assert not result.stdout and result.stderr
    checks += 1
    return result.stdout if ok or report else result.stderr


def diagnose(args, *, issue=None, mode=None):
    raw = call(program, "check", "--json", *args, ok=issue is None, report=True)
    assert json.loads(raw) == dict(schema=1, status="failed" if issue else "passed",
                                  mode=mode, issue=issue, networkChecked=False,
                                  bridgeChecked=False, tunnelStarted=False)


with tempfile.TemporaryDirectory(dir=Path.home()) as base:
    root = Path(base).resolve()
    program = root / "Test & App" / "devkey-tunnel"
    program.parent.mkdir(mode=0o700)
    shutil.copy2(tools / "devkey-tunnel", program)
    # The install guide works before any plan or credentials exist.
    guide = "https://github.com/ZhichengHuang/DevKey/blob/main/docs/apple.md#iphone-%E7%9C%9F%E6%9C%BA"
    assert guide.encode() in call(program, "app")
    assert json.loads(call(program, "app", "--json")) == {
        "schema": 1, "platform": "iPhone", "distribution": "development-build",
        "source": "https://github.com/ZhichengHuang/DevKey", "guide": guide,
        "installUrl": None, "approvalUniversalLinks": False, "pairing": "devkey-pair",
        "approval": "signed-inbox", "deviceChecked": False,
    }
    for opts in [("--open",), ("--qr",), ("--json", "--qr"), ("https://other.example.org",)]:
        call(program, "app", *opts, ok=False)
    assert list(root.iterdir()) == [program.parent]
    creds = root / "Private Fixtures"
    creds.mkdir(mode=0o700)
    config = creds / (uuid + ".json")
    sample = dict(TunnelID=uuid, TunnelSecret=secret, AccountTag=account, Endpoint="")
    config.write_text(json.dumps(sample))
    config.chmod(0o600)
    for mode, port in (("preview", 8791), ("system", 8792)):
        legacy = ["example.org", root / ("Legacy " + mode), "--" + mode, "studio", uuid, creds]
        call(tools / "devkey-site", "prepare", *legacy)
        call(program, "check", *legacy, ok=False)
        diagnose(legacy, issue="home")
        for action in ("verify-https", "wait-inbox", "pair"):
            call(program, action, *legacy, ok=False)
        wrong = ["example.org", root / ("Other " + mode), "--" + mode, "studio", uuid, creds,
                 "--private-home", "/Users/Other"]
        call(tools / "devkey-site", "prepare", *wrong)
        call(program, "check", *wrong, ok=False)
        diagnose(wrong, issue="home")
        plan = root / ("Plan & " + mode)
        args = ["example.org", plan, "--" + mode, "studio", uuid, creds, "--subdomain", mode + "-test", "--private-home", root]
        call(tools / "devkey-site", "prepare", *args)
        # Mirror cloudflared's read-only file, without adding write permission.
        config.chmod(0o400)
        call(program, "check", *args)
        diagnose(args, mode=mode)
        assert config.stat().st_mode & 0o7777 == 0o400
        assert json.loads(config.read_bytes()) == sample
        diagnose(args + ["--https", "other.example.org"], issue="plan")
        call(program, "check", *args[:-3], "changed", *args[-2:], ok=False)
        assert b"private interactive Mac terminal" in call(program, "pair", *args, ok=False)
        # Reject additional destinations and mismatches before a helper or network call.
        for action in ("verify-https", "wait-inbox", "pair"):
            call(program, action, *args, "--https", "other.example.org", ok=False)
            call(program, action, *args[:-3], "changed", *args[-2:], ok=False)
        label = "dev.devkey.tunnel." + mode
        plist = root / (label + ".plist")
        call(program, "agent", root / "arbitrary.plist", *args, ok=False)
        login = root / "Library" / "LaunchAgents"
        login.mkdir(mode=0o700, parents=True, exist_ok=True)
        call(program, "agent", login / plist.name, *args, ok=False)
        assert not (login / plist.name).exists()
        call(program, "agent", plist, *args)
        call(program, "agent", plist, *args, ok=False)
        assert plist.stat().st_mode & 0o7777 == 0o600
        data = plist.read_bytes()
        assert secret.encode() not in data and account.encode() not in data and b"TUNNEL_TOKEN" not in data
        assert plistlib.loads(data) == {
            "Label": label, "ProgramArguments": [str(program), "run", *map(str, args)],
            "LimitLoadToSessionType": "Aqua", "RunAtLoad": True, "StartInterval": 90,
            "ThrottleInterval": 60, "ProcessType": "Background", "Umask": 63}
        if sys.platform == "darwin":
            subprocess.run(["/usr/bin/plutil", "-lint", str(plist)], capture_output=True, check=True)
        call(program, "check-agent", plist, *args)
        plist.write_bytes(data.replace(b"<string>run</string>", b"<string>probe</string>"))
        call(program, "check-agent", plist, *args, ok=False)
        plist.write_bytes(data)
        plist.chmod(0o400)
        call(program, "check-agent", plist, *args, ok=False)
        plist.chmod(0o600)
        config.chmod(0o600)
        legacy_sample = dict(sample, TunnelName="local")
        del legacy_sample["Endpoint"]
        config.write_text(json.dumps(legacy_sample))
        diagnose(args, mode=mode)
        for bad, issue in [
            (dict(sample, TunnelID=other), "tunnelId"),
            (dict(sample, TunnelSecret=""), "tunnelSecret"),
            (dict(sample, TunnelSecret=sentinel), "tunnelSecret"),
            (dict(sample, TunnelSecret=base64.b64encode(bytes(31)).decode()), "tunnelSecret"),
            (dict(sample, Endpoint="https://example.org"), "endpoint"),
            (dict(sample, Endpoint="fed"), "endpoint"),
            (dict(sample, Endpoint=None), "credentialFormat"),
            (dict(sample, token=secret), "credentialFormat"),
            (dict(sample, AccountTag=""), "accountTag"),
            (dict(sample, AccountTag=sentinel), "accountTag"),
        ]:
            config.write_text(json.dumps(bad))
            diagnose(args, issue=issue)
            # A later macOS or terminal check could also fail. Verify that
            # every entry point actually stopped on the credential instead.
            rejected = call(program, "check", *args, ok=False)
            for action in ("probe", "verify-https", "pair", "wait-inbox", "run"):
                assert call(program, action, *args, ok=False) == rejected
            assert call(program, "check-agent", plist, *args, ok=False) == rejected
        config.write_text(json.dumps(sample))
        creds.chmod(0o755)
        diagnose(args, issue="credentialDirectory")
        creds.chmod(0o700)
        for bits in [0o440, 0o644, 0o700, 0o660]:
            config.chmod(bits)
            diagnose(args, issue="credentialFile")
            call(program, "check", *args, ok=False)
        config.chmod(0o600)
        route = plan / (mode + "-studio") / "tunnel.yml"
        raw = route.read_text()
        origin = f"'unix:{root}/.devkey-bridge/{mode}.sock'"
        assert origin in raw and "127.0.0.1" not in raw
        assert str(root) not in (plan / "hosts.tsv").read_text()
        route.write_text(raw.replace(origin, f"http://127.0.0.1:{port}"))
        diagnose(args, issue="plan")
        call(program, "check", *args, ok=False)
        call(program, "check-agent", plist, *args, ok=False)
        for action in ("verify-https", "wait-inbox", "pair"):
            call(program, action, *args, ok=False)
        route.write_text(raw)
        call(program, "check-agent", plist, *args)

print(f"Verified {checks} offline tunnel CLI cases, private launch agents and redacted failures.")
