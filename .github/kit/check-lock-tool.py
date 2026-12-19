"""Exercise a trusted preview binary without ever observing a console."""
from pathlib import Path
import subprocess
import sys
import tempfile

tool = Path(sys.argv[1]).resolve(strict=True)
assert tool.is_file()
canary = "PRIVATE_ARGUMENT_CANARY"
with tempfile.TemporaryDirectory() as temp:
    def run(*args):
        return subprocess.run([tool, *args], cwd=temp, env={"HOME": temp, "PATH": "/usr/bin:/bin"},
                              input="", capture_output=True, encoding="utf-8", timeout=5)

    help_text = run("--help")
    assert help_text.returncode == 0 and not help_text.stderr
    assert "./devkey-lock-check observe" in help_text.stdout
    assert "不会解锁" in help_text.stdout and "不能证明手机审批" in help_text.stdout
    for args in [[], ["unlock"], ["--system", "observe"], ["observe", canary],
                 ["--help", canary], [canary]]:
        bad = run(*args)
        assert bad.returncode == 1 and not bad.stdout
        assert "--help" in bad.stderr and canary not in bad.stderr
    redirected = run("observe")
    assert redirected.returncode == 1 and not redirected.stdout
    assert "45 秒" not in redirected.stderr and "预检通过" not in redirected.stderr
    assert ("私人交互终端" if sys.platform == "darwin" else "Apple Silicon Mac") in redirected.stderr
    assert not list(Path(temp).iterdir())
print("Verified lock observer help, six argument refusals and noninteractive refusal.")
