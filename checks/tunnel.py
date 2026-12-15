"""Check the unpacked connector with private synthetic plans. No login or network."""
import json
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile

tools = Path(sys.argv[1]).resolve()
secret = "synthetic-secret-do-not-log"
uuid = "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2"
other = "b1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2"
checks = 0


def call(program, *args, ok=True):
    global checks
    result = subprocess.run([program, *args], stdin=subprocess.DEVNULL, capture_output=True, timeout=10,
                            env={"HOME": str(root), "PATH": "/usr/bin:/bin", "TUNNEL_TOKEN": secret})
    assert (result.returncode == 0) == ok, (args[0], result.returncode, result.stderr[:120])
    raw = result.stdout + result.stderr
    for private in [str(root), secret, uuid, other, "example.org"]:
        assert private.encode() not in raw
    if not ok:
        assert not result.stdout and result.stderr
    checks += 1
    return result.stdout if ok else result.stderr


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
    sample = dict(TunnelID=uuid, TunnelSecret=secret, AccountTag="test-tag", TunnelName="local")
    config.write_text(json.dumps(sample))
    config.chmod(0o600)
    for mode, port in (("preview", 8791), ("system", 8792)):
        legacy = ["example.org", root / ("Legacy " + mode), "--" + mode, "studio", uuid, creds]
        call(tools / "devkey-site", "prepare", *legacy)
        call(program, "check", *legacy, ok=False)
        for action in ("verify-https", "wait-inbox", "pair"):
            call(program, action, *legacy, ok=False)
        wrong = ["example.org", root / ("Other " + mode), "--" + mode, "studio", uuid, creds,
                 "--private-home", "/Users/Other"]
        call(tools / "devkey-site", "prepare", *wrong)
        call(program, "check", *wrong, ok=False)
        plan = root / ("Plan & " + mode)
        args = ["example.org", plan, "--" + mode, "studio", uuid, creds, "--subdomain", mode + "-test", "--private-home", root]
        call(tools / "devkey-site", "prepare", *args)
        call(program, "check", *args)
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
        assert secret.encode() not in data and b"test-tag" not in data and b"TUNNEL_TOKEN" not in data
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
        for bad in [dict(sample, TunnelID=other), dict(sample, TunnelSecret=""),
                    dict(sample, token=secret), dict(sample, AccountTag="")]:
            config.write_text(json.dumps(bad))
            call(program, "check", *args, ok=False)
            call(program, "check-agent", plist, *args, ok=False)
        config.write_text(json.dumps(sample))
        config.chmod(0o644)
        call(program, "check", *args, ok=False)
        config.chmod(0o600)
        route = plan / (mode + "-studio") / "tunnel.yml"
        raw = route.read_text()
        origin = f"'unix:{root}/.devkey-bridge/{mode}.sock'"
        assert origin in raw and "127.0.0.1" not in raw
        assert str(root) not in (plan / "hosts.tsv").read_text()
        route.write_text(raw.replace(origin, f"http://127.0.0.1:{port}"))
        call(program, "check", *args, ok=False)
        call(program, "check-agent", plist, *args, ok=False)
        for action in ("verify-https", "wait-inbox", "pair"):
            call(program, action, *args, ok=False)
        route.write_text(raw)
        call(program, "check-agent", plist, *args)

print(f"Verified {checks} offline tunnel CLI cases, private launch agents and redacted failures.")
