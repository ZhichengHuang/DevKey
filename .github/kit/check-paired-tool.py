"""The packaged acceptance tool must never start a test from a pipe."""
from pathlib import Path
import subprocess
import sys
import tempfile

tool = Path(sys.argv[1]).resolve(strict=True)
assert tool.is_file()
canary = "PRIVATE_ARGUMENT_CANARY"
with tempfile.TemporaryDirectory() as temp:
    app = f"{temp}/{canary}/DevKey.app"

    def run(*args):
        return subprocess.run([tool, *args], cwd=temp,
                              env={"HOME": temp, "PATH": "/nonexistent", "DEVKEY_PAIRED_TEST": "revoke"},
                              input="", capture_output=True, encoding="utf-8", timeout=5)

    help_text = run("--help")
    assert help_text.returncode == 0 and not help_text.stderr
    assert "./devkey-paired-check check" in help_text.stdout
    assert all(word in help_text.stdout for word in ("不提交申请", "不会解锁", "其他有效授权", "locked-deny", "仅拒绝", "0 次"))
    for args in [[], ["check"], ["check", "DevKey.app"], ["revoke", app, canary],
                 ["unlock", app], ["--system", app], ["--help", app], ["wake", "/a/../DevKey.app"]]:
        bad = run(*args)
        assert bad.returncode == 1 and not bad.stdout
        assert "--help" in bad.stderr and canary not in bad.stderr
    for mode in ("check", "deny", "locked-deny", "locked", "revoke", "wake"):
        result = run(mode, app)
        assert result.returncode == 1 and not result.stdout and canary not in result.stderr
        assert ("私人交互终端" if sys.platform == "darwin" else "Apple Silicon Mac") in result.stderr
    assert not list(Path(temp).iterdir())
print("Verified paired preview help, eight argument refusals and six noninteractive refusals.")
