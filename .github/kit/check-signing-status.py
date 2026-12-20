"""Exercise real Security.framework metadata on a disposable hosted Mac only."""
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile

if not (__debug__ and sys.platform == "darwin" and os.geteuid() != 0 and
        os.environ.get("GITHUB_ACTIONS") == "true" and
        os.environ.get("DEVKEY_CI_HOST") == "github-hosted" and len(sys.argv) == 3):
    sys.exit("Requires a disposable GitHub-hosted Mac.")
binary, observer = (Path(p).resolve(strict=True) for p in sys.argv[1:])
environment = {k: v for k, v in os.environ.items() if not k.startswith("DEVKEY_")}


def security(*args):
    result = subprocess.run(["/usr/bin/security", *args], env=environment, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=15)
    assert result.returncode == 0, args[0]
    return result.stdout


def settings():
    return security("default-keychain", "-d", "user"), security("list-keychains", "-d", "user")


def check(selected, expected):
    env = environment.copy()
    if selected is not None:
        env["DEVKEY_SIGNING_KEYCHAIN"] = str(selected)
    before = settings()
    for tool in [binary, observer]:
        result = subprocess.run([tool, "signing-status"], env=env, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=10)
        assert not result.stderr and result.returncode == (0 if expected == "unlocked" else 2), expected
        assert json.loads(result.stdout) == {"signingKeychain": expected, "signingTested": False}, expected
    assert settings() == before, "status changed default or search list"
    print("Verified signing-status", expected)


def check_codex(path, expected):
    before = settings()
    script = Path(__file__).with_name("check-desktop-mcp.py")
    env = dict(environment, DEVKEY_FIXTURE_CHAIN=str(path), DEVKEY_FIXTURE_STATUS=expected)
    subprocess.run([sys.executable, "-I", script, observer, "--codex", "--signing"], env=env,
                   stdin=subprocess.DEVNULL, check=True, timeout=75)
    assert settings() == before, "observer changed default or search list"


with tempfile.TemporaryDirectory(dir=os.environ["RUNNER_TEMP"]) as tmp:
    path = Path(tmp).resolve() / "Empty fixture.keychain-db"
    check(None, "notSelected")
    check(path, "invalid")
    # This newly created empty test file never holds an identity or an item.
    # No existing keychain is ever a target of these fixture operations.
    password = secrets.token_hex(24)
    security("create-keychain", "-p", password, str(path))
    try:
        assert path.is_file() and not path.is_symlink()
        path.chmod(0o600)
        security("unlock-keychain", "-p", password, str(path))
        check(path, "unlocked")
        security("lock-keychain", str(path))
        check(path, "locked")
        check_codex(path, "locked")
        check(path, "locked")
        security("unlock-keychain", "-p", password, str(path))
        check(path, "unlocked")
        check_codex(path, "unlocked")
    finally:
        security("delete-keychain", str(path))
