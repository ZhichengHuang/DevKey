"""Read-only integration check on a clean Mac runner. Never touch LaunchAgents."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

binary = Path(sys.argv[1]).resolve(strict=True)
assert __debug__ and os.getuid() != 0


def query(target):
    return subprocess.run(
        ["/bin/launchctl", "print", target], stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5,
        env={}, cwd="/",
    ).returncode


with tempfile.TemporaryDirectory() as temp:
    root = Path(temp)
    env = dict(HOME=temp, DEVKEY_HOME=temp, PATH=temp)
    domain = f"gui/{os.getuid()}"
    for system in [False, True]:
        mode = "system" if system else "preview"
        label = "dev.devkey.tunnel." + mode
        args = [binary] + (["--system"] if system else []) + ["check-tunnel-login"]
        fake = root / "Library" / "LaunchAgents" / (label + ".plist")
        fake.parent.mkdir(parents=True, exist_ok=True)
        fake.write_text("private-fixture")
        for extra in [[], ["private-fixture"]]:
            proc = subprocess.run(args + extra, env=env, capture_output=True,
                                  stdin=subprocess.DEVNULL, timeout=7, cwd=root)
            assert all(item.encode() not in proc.stderr + proc.stdout
                       for item in [temp, "private-fixture", label])
            if extra or sys.platform != "darwin":
                assert proc.returncode != 0 and not proc.stdout
                continue
            # The CI account must be clean. Also exercise a VM with no GUI
            # domain: it must report unknown rather than a successful check.
            gui = query(domain) == 0
            status = query(domain + "/" + label)
            assert status != 0, "unexpected service on the clean runner"
            if gui:
                assert status == 113, f"unrecognized service absence exit {status}"
            assert json.loads(proc.stdout) == dict(
                version=1, preview=not system, loginFile=False,
                jobLoaded=False if gui else None, clear=gui,
            )
            assert (proc.returncode == 0) == gui
            print("Verified", mode, "login status with", "GUI domain" if gui else "no GUI domain")
        assert fake.read_text() == "private-fixture"
        assert not (root / "control.sock").exists()
    assert sorted(p.name for p in root.iterdir()) == ["Library"]
print("Verified tunnel login argument boundaries and isolated home handling.")
