"""Verify the shipped trial cannot be invoked by a pipe, without touching a keychain."""
import json
import os
import subprocess
import sys
from pathlib import Path

if not __debug__ or len(sys.argv) != 2:
    raise SystemExit("Pass the path to devkey-signing-trial")
binary = Path(sys.argv[1]).resolve(strict=True)
env = {"PATH": "/usr/bin:/bin", "DEVKEY_SIGNING_KEYCHAIN": "/PRIVATE",
       "DEVKEY_MAC_IDENTITY": "Apple Development: PRIVATE",
       "DEVKEY_IOS_IDENTITY": "Apple Distribution: PRIVATE"}


def invoke(*args):
    result = subprocess.run([binary, *args], input=b"TRY MAC LOCK\n", env=env,
                            capture_output=True, timeout=5)
    assert b"PRIVATE" not in result.stdout + result.stderr
    return result


help_text = invoke("--help")
assert help_text.returncode == 0 and b"--on-lock" in help_text.stdout and not help_text.stderr
for args in ((), ("mcp", "mac"), ("mac", "--default-file"), ("ios", "PRIVATE.app"),
             ("mac", "--on-lock", "--yes")):
    result = invoke(*args)
    assert result.returncode == 2 and not result.stdout and result.stderr == help_text.stdout
for target in ("mac", "ios"):
    for flags in ([], ["--on-lock"]):
        result = invoke(target, *flags)
        assert result.returncode == 2 and not result.stderr
        assert json.loads(result.stdout) == {
            "issue": "foregroundRequired" if sys.platform == "darwin" and os.uname().machine == "arm64" else "unsupported",
            "diagnostic": None, "codesignStarted": False, "stableLockObserved": False,
            "dryRunPassed": False,
        }
print("Verified trial refuses redirected input, arbitrary targets and unattended signing.")
