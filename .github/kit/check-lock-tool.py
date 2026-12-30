"""Only the hosted Mac job requests live metadata-only observations."""
import json
import os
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
    assert "./devkey-lock-check observe-signing 10" in help_text.stdout
    assert "不会解锁" in help_text.stdout and "不能证明手机审批" in help_text.stdout
    assert "./devkey-lock-check status" in help_text.stdout and "wait-clear 300" in help_text.stdout
    assert "./devkey-lock-check mcp" in help_text.stdout
    assert "signing-status" in help_text.stdout and "mcp --signing-keychain" in help_text.stdout
    assert "./devkey-lock-check wait-signing 300" in help_text.stdout
    assert "watch-signing 300" in help_text.stdout and "mcp --signing-watch" in help_text.stdout
    assert "wait-signing-review 300" in help_text.stdout and "mcp --signing-review" in help_text.stdout
    assert "wait_for_signing_review" in help_text.stdout
    assert "watch-screen 120" in help_text.stdout
    assert "wait_for_screen_interruption" in help_text.stdout
    assert "mcp --screen-watch" in help_text.stdout
    assert "mcp --screen-only" in help_text.stdout and "screen-status" in help_text.stdout
    assert "mcp --signing-policy" in help_text.stdout and " signing-policy " in help_text.stdout
    assert "--recheck" in help_text.stdout
    for mode in ["observe-signing-cycle", "observe-default-cycle", "wait-signing-review", "wait-default-review"]:
        for invalid in [["19"], ["020"], ["601"], ["30", canary], ["30", "--recheck"]]:
            bad=run(mode,*invalid,"--recheck")
            assert bad.returncode==1 and not bad.stdout and "--help" in bad.stderr and canary not in bad.stderr
        if sys.platform != "darwin":
            denied=run(mode,"20","--recheck")
            assert denied.returncode==1 and "Apple Silicon Mac" in denied.stderr
    for mode, flag, tool_name in [("observe-default-cycle", "--default-cycle", "observe_default_lock_cycle"),
                                  ("observe-signing-cycle", "--signing-cycle", "observe_signing_lock_cycle"),
                                  ("watch-default", "--default-watch", "watch_default_keychain"),
                                  ("wait-default-review", "--default-review", "wait_for_default_review")]:
        assert mode + " 300" in help_text.stdout and "mcp " + flag in help_text.stdout
        assert tool_name in help_text.stdout
        for args in [[mode], [mode, "9"], [mode, "601"], [mode, "010"], [mode, "10", canary],
                     ["mcp", flag, canary], ["mcp", flag, "--signing-keychain"]]:
            bad = run(*args)
            assert bad.returncode == 1 and not bad.stdout and canary not in bad.stderr
            assert "--help" in bad.stderr
        if sys.platform != "darwin":
            denied = run(mode, "10")
            assert denied.returncode == 1 and not denied.stdout and "Apple Silicon Mac" in denied.stderr
    for args in [["signing-policy", canary], ["mcp", "--signing-policy", canary],
                 ["mcp", "--signing-policy", "--signing-keychain"], ["mcp", "--screen-only", "--signing-policy"],
                 ["wait-signing"], ["wait-signing", "10", canary], ["wait-signing", canary],
                 ["wait-signing", "0"], ["wait-signing", "601"], ["wait-signing", "010"],
                 ["mcp", "--screen-watch", "--signing-keychain"], ["mcp", "--screen-watch", canary],
                 ["mcp", "--screen-watch", "--screen-only"], ["mcp", "--screen-only", "--signing-keychain"], ["mcp", "--signing-keychain", "--screen-only"],
                 ["mcp", "--screen-only", canary], ["screen-status", canary], ["mcp", "--signing-keychain", canary], ["signing-status", canary], ["mcp", canary], ["status", canary], ["wait-clear", "60", canary], ["wait-clear", canary],
                 ["observe-signing"], ["observe-signing", canary], ["observe-signing", "10", canary],
                 ["observe-signing", "9"], ["observe-signing", "601"], ["observe-signing", "010"],
                 ["wait-signing-review"], ["wait-signing-review", "9"], ["wait-signing-review", "601"],
                 ["wait-signing-review", "010"], ["wait-signing-review", "10", canary],
                 ["mcp", "--signing-review", "--signing-watch"], ["mcp", "--signing-review", canary],
                 ["watch-signing"], ["watch-signing", "9"], ["watch-signing", "601"],
                 ["watch-signing", "010"], ["watch-signing", "10", canary], ["watch-signing", canary],
                 ["mcp", "--signing-watch", "--screen-only"], ["mcp", "--signing-watch", canary],
                 ["watch-screen"], ["watch-screen", "9"], ["watch-screen", "301"], ["watch-screen", "010"],
                 ["watch-screen", "10", canary], ["watch-screen", canary],
                 ["wait-clear"], ["wait-clear", "9"], ["wait-clear", "601"],
                 ["wait-clear", "+10"], ["wait-clear", "030"], [], ["unlock"], ["--system", "observe"], ["observe", canary],
                 ["--help", canary], [canary]]:
        bad = run(*args)
        assert bad.returncode == 1 and not bad.stdout
        assert "--help" in bad.stderr and canary not in bad.stderr
    for args in [["observe"], ["observe-signing", "10"]]:
        redirected = run(*args)
        assert redirected.returncode == 1 and not redirected.stdout
        assert "45 秒" not in redirected.stderr and "预检通过" not in redirected.stderr
        assert ("私人交互终端" if sys.platform == "darwin" else "Apple Silicon Mac") in redirected.stderr
    assert not list(Path(temp).iterdir())
    if sys.platform != "darwin":
        for args in [["wait-signing-review", "10"], ["watch-signing", "10"], ["watch-screen","10"], ["status"], ["signing-policy"], ["screen-status"], ["signing-status"], ["wait-signing", "10"], ["wait-clear", "10"]]:
            denied = run(*args)
            assert denied.returncode == 1 and not denied.stdout and "Apple Silicon Mac" in denied.stderr
    if sys.argv[2:] == ["--runner-status"]:
        assert sys.platform == "darwin" and os.environ.get("GITHUB_ACTIONS") == "true"
        # Do not log the result or query identities. A runner may have no
        # interactive console or no default file keychain.
        r = subprocess.run([tool, "status"], cwd=temp, env={"HOME": os.environ["HOME"], "PATH": "/usr/bin:/bin"},
                           input="", capture_output=True, encoding="utf-8", timeout=10)
        assert r.returncode == 0 and not r.stderr
        result = json.loads(r.stdout)
        assert result["screen"] in ["unknown", "locked", "noLockSignal"]
        assert result["defaultFileKeychain"] in ["unknown", "locked", "unlocked"]
        assert result["uiTested"] is False and result["signingTested"] is False
        assert set(result) == {"screen", "defaultFileKeychain", "uiTested", "signingTested"}
        assert r.stdout == json.dumps(result, separators=(",", ":")) + "\n"
        # No changes to the hosted user's default keychain or search list.
        # A usable default file or a GUI session is not guaranteed on CI.
        for mode in ["watch-default", "wait-default-review"]:
            sample = subprocess.run([tool, mode, "10"], cwd=temp,
                                    env={"HOME": os.environ["HOME"], "PATH": "/usr/bin:/bin",
                                         "DEVKEY_SIGNING_KEYCHAIN": canary},
                                    input="", capture_output=True, encoding="utf-8", timeout=20)
            assert not sample.stderr and canary not in sample.stdout
            rows = [json.loads(line) for line in sample.stdout.splitlines()]
            for row in rows:
                assert row["signingTested"] is row["uiTested"] is row["resumeAllowed"] is False
                assert not set(row) - {"event", "firstScreenLockMs", "lastSample", "keychainLockObserved",
                                       "signingTested", "uiTested", "resumeAllowed"}
                reading = row["lastSample"]
                if reading is not None:
                    assert set(reading) == {"elapsedMs", "screen", "defaultFileKeychain"}
                    assert reading["screen"] in ("unknown", "locked", "noLockSignal")
                    assert reading["defaultFileKeychain"] in ("unavailable", "locked", "unlocked")
            last = rows[-1]
            assert sample.returncode == {"keychainLocked": 2, "interrupted": 3, "timeout": 4,
                                         "reviewRequired": 0}[last["event"]]
            if sample.returncode == 0:
                assert mode == "wait-default-review" and last["lastSample"]["elapsedMs"] >= 2000
                assert last["lastSample"]["defaultFileKeychain"] == "unlocked"
                assert last["lastSample"]["screen"] == "noLockSignal"
            if sample.returncode == 2:
                assert mode == "watch-default" and last["lastSample"]["defaultFileKeychain"] == "locked"
        print("Verified bounded default file observations and redacted CLI results.")
        r = run("screen-status")
        assert r.returncode == 0 and not r.stderr
        v = json.loads(r.stdout)
        assert v["screen"] in ("unknown", "locked", "noLockSignal")
        assert v == {"screen": v["screen"], "uiTested": False, "resumeAllowed": False}
        watch = subprocess.run([tool, "watch-screen", "10"], cwd=temp,
                               env={"HOME": temp, "PATH": "/usr/bin:/bin"}, input="",
                               capture_output=True, encoding="utf-8", timeout=20)
        assert not watch.stderr
        rows = [json.loads(line) for line in watch.stdout.splitlines()]
        assert 1 <= len(rows) <= 2
        if len(rows) == 2:
            assert rows[0] == dict(event="watching", uiTested=False, resumeAllowed=False)
        last = rows[-1]
        assert watch.returncode == {"lockObserved": 2, "interrupted": 3, "timeout": 4}[last["event"]]
        assert isinstance(last["lockObserved"], bool)
        if last["event"] != "interrupted":
            assert last["lockObserved"] == (last["event"] == "lockObserved")
        assert last == dict(event=last["event"], uiTested=False, resumeAllowed=False,
                            lockObserved=last["lockObserved"])
        print("Verified Apple Silicon watch-screen event", last["event"])
        print("Verified Apple Silicon screen-status with no keychain fields.")
        print("Verified packaged Apple Silicon status output without identities or sign requests.")
print("Verified lock observer help, strict arguments and noninteractive observation refusal.")
