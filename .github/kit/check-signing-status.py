"""Exercise real Security.framework metadata on a disposable hosted Mac only."""
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import time

if not (__debug__ and sys.platform == "darwin" and os.geteuid() != 0 and
        os.environ.get("GITHUB_ACTIONS") == "true" and
        os.environ.get("DEVKEY_CI_HOST") == "github-hosted" and len(sys.argv) == 4):
    sys.exit("Requires a disposable GitHub-hosted Mac.")
binary, observer, probe = (Path(p).resolve(strict=True) for p in sys.argv[1:])
environment = {k: v for k, v in os.environ.items() if not k.startswith("DEVKEY_")}


def security(*args):
    result = subprocess.run(["/usr/bin/security", *args], env=environment, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=15)
    assert result.returncode == 0, args[0]
    return result.stdout


def settings():
    return security("default-keychain", "-d", "user"), security("list-keychains", "-d", "user")


def check_codesign_failure(path):
    # Only exercise Apple's missing-identity path against the empty test
    # keychain. No personal identity, key import, timestamp request or signing.
    before = settings()
    target = path.parent / "PRIVATE_COPY"
    data = probe.read_bytes()
    target.write_bytes(data)
    target.chmod(0o700)
    failure = subprocess.run(
        ["/usr/bin/codesign", "--force", "--dryrun", "--timestamp=none",
         "--keychain", str(path), "--sign", "PRIVATE_MISSING_" + secrets.token_hex(16), target],
        env=dict(environment, LC_ALL="C"), stdin=subprocess.DEVNULL,
        capture_output=True, timeout=15)
    assert failure.returncode != 0 and failure.stderr
    result = subprocess.run([probe, "explain-failure"], input=failure.stderr,
                            env=environment, capture_output=True, timeout=5)
    assert result.returncode == 2 and not result.stderr and b"PRIVATE" not in result.stdout
    report = json.loads(result.stdout)
    assert report["diagnostic"] == "identityNotFound", report["diagnostic"]
    assert not report["signingTested"] and not report["keychainChecked"] and not report["retryAllowed"]
    # Wrap the real diagnostic in an Xcode-shaped fixture. Do not rerun
    # codesign or pass command arguments from the test into the log.
    log = (b"    /usr/bin/codesign --force --sign PRIVATE PRIVATE\n" + failure.stderr.rstrip(b"\r\n")
           + b"\nCommand CodeSign failed with a nonzero exit code\n")
    parsed = subprocess.run([probe, "explain-xcode"], input=log, env=environment,
                            capture_output=True, timeout=5)
    assert parsed.returncode == 2 and not parsed.stderr and b"PRIVATE" not in parsed.stdout
    findings = json.loads(parsed.stdout)["findings"]
    assert len(findings) == 1 and findings[0]["diagnostic"] == "identityNotFound"
    assert findings[0]["firstLine"] == log.count(b"\n")
    print("Verified Xcode fixture with real missing identity stderr and no repeated signing.")
    assert target.read_bytes() == data and settings() == before
    print("Verified real codesign missing-identity dry run on a disposable empty keychain, unchanged target and redacted diagnosis.")


def check_probe(env, state):
    for target, label in [("mac", "Developer ID Application: PRIVATE_FIXTURE (TESTTEAM01)"),
                          ("ios", "Apple Development: PRIVATE_FIXTURE")]:
        inputs = dict(env)
        inputs[f"DEVKEY_{target.upper()}_IDENTITY"] = label
        result = subprocess.run([probe, target], env=inputs, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=40)
        assert result.returncode == 2 and not result.stderr
        assert b"PRIVATE" not in result.stdout
        assert json.loads(result.stdout) == {
            "signingKeychain": state,
            "identity": "missing" if state == "unlocked" else "notChecked",
            "signingTested": False,
        }
        combined = subprocess.run([probe, "diagnose", target], env=inputs, stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=40)
        assert combined.returncode == 2 and not combined.stderr and b"PRIVATE" not in combined.stdout
        report = json.loads(combined.stdout)
        assert report["screen"] in ("unknown", "locked", "noLockSignal")
        assert report == dict(json.loads(result.stdout), target=target, screen=report["screen"],
                              uiTested=False, resumeAllowed=False)
    print("Verified archived signing visibility on Mac for", state)


def check_policy(env, state, enabled=True, sleep=True):
    # Exercise the archived CLI only against the fixture below.
    result = subprocess.run([observer, "signing-policy"], env=env, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=10)
    known = state == "unlocked"
    assert not result.stderr and result.returncode == (0 if known else 2), state
    if known:
        # Compare with Apple's own view of this empty fixture. The system
        # tool includes a path in its diagnostic. Never log that output.
        info = subprocess.run(["/usr/bin/security", "show-keychain-info", env["DEVKEY_SIGNING_KEYCHAIN"]],
                              env=environment, stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
        assert info.returncode == 0
        text = info.stderr + info.stdout
        assert (b" lock-on-sleep" in text) == sleep
        assert (b" timeout=3671s" if enabled else b" no-timeout") in text
    report = json.loads(result.stdout)
    expected = {
        "signingKeychain": state, "policyChecked": known,
        "lockOnSleep": sleep if known else None,
        "idleLockEnabled": enabled if known else None,
        "idleLockSeconds": 3671 if known and enabled else None,
        "signingTested": False, "resumeAllowed": False,
    }
    assert report == expected, (state, [k for k in expected if report.get(k) != expected[k]])
    print("Verified read-only auto-lock settings", state,
          ("sleep" if sleep else "no sleep", "timeout" if enabled else "no timeout") if known else "unknown")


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
    if expected in ("invalid", "notSelected"):
        result = subprocess.run([observer, "wait-signing", "10"], env=env, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=5)
        assert result.returncode == 1 and not result.stdout
        assert selected is None or os.fsencode(selected) not in result.stderr
    check_policy(env, expected)
    check_probe(env, expected)
    assert settings() == before, "status changed default or search list"
    print("Verified signing-status", expected)


def check_build_hint(path, state):
    test = "build_hint::tests::hosted_empty_file_reports_real_lock_state"
    before = settings()
    result = subprocess.run([
        "cargo", "test", "--locked", "--manifest-path", "devkey/desktop/Cargo.toml",
        "--target-dir", str(Path(os.environ["RUNNER_TEMP"]) / "cli"),
        "--lib", test, "--", "--ignored", "--exact"],
        env=dict(os.environ, DEVKEY_EMPTY_BUILD_FIXTURE=str(path), DEVKEY_EMPTY_BUILD_LOCK=state),
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True, timeout=90)
    assert result.returncode == 0 and ("test " + test + " ... ok") in result.stdout.splitlines()
    assert settings() == before
    print("Verified Mac build hint with disposable file", state, "and unchanged keychain selection.")


def check_release(path, locked):
    # Use the same disposable empty keychain. No build, codesign invocation,
    # developer certificate or access to an existing signing key is required.
    team = "TESTTEAM01"
    env = dict(environment, DEVKEY_SIGNING_KEYCHAIN=str(path), DEVKEY_APPLE_TEAM_ID=team,
               DEVKEY_MAC_IDENTITY=f"Developer ID Application: PRIVATE_FIXTURE ({team})")
    before = settings()
    result = subprocess.run([binary, "preflight", "release"], env=env, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=90)
    assert result.returncode == 2 and not result.stderr
    assert all(secret not in result.stdout for secret in (b"PRIVATE_FIXTURE", team.encode(), os.fsencode(path)))
    report = json.loads(result.stdout)
    assert report["target"] == "release" and report["passed"] is False and "next" not in report
    checks = {row["check"]: row for row in report["checks"]}
    assert checks["team"]["passed"] is True
    assert checks["signing-keychain"]["passed"] == (not locked)
    if locked:
        assert "已锁定" in checks["signing-keychain"]["action"]
        assert "developer-id" not in checks
    else:
        assert checks["developer-id"]["passed"] is False
        assert "DEVKEY_MAC_IDENTITY" in checks["developer-id"]["action"]
    assert settings() == before, "release preflight changed default or search list"
    print("Verified release preflight with", "locked" if locked else "unlocked empty", "keychain")


def check_codex(path, expected):
    before = settings()
    script = Path(__file__).with_name("check-desktop-mcp.py")
    env = dict(environment, DEVKEY_FIXTURE_CHAIN=str(path), DEVKEY_FIXTURE_STATUS=expected)
    subprocess.run([sys.executable, "-I", script, observer, "--codex", "--signing"], env=env,
                   stdin=subprocess.DEVNULL, check=True, timeout=75)
    subprocess.run([sys.executable, "-I", script, observer, "--codex", "--signing-policy"], env=env,
                   stdin=subprocess.DEVNULL, check=True, timeout=75)
    subprocess.run([sys.executable, "-I", script, observer, "--codex", "--signing-review"], env=env,
                   stdin=subprocess.DEVNULL, check=True, timeout=75)
    subprocess.run([sys.executable, "-I", script, observer, "--codex", "--signing-watch"], env=env,
                   stdin=subprocess.DEVNULL, check=True, timeout=75)
    if expected == "unlocked":
        subprocess.run([sys.executable, "-I", script, observer, "--signing-watch"], env=env,
                       stdin=subprocess.DEVNULL, check=True, timeout=75)
    for flag in ["--build-mac", "--build-ios"]:
        subprocess.run([sys.executable, "-I", script, probe, "--codex", flag], env=env,
                       stdin=subprocess.DEVNULL, check=True, timeout=75)
    assert settings() == before, "observer changed default or search list"


def check_relock_during_review(path, release):
    before = settings()
    env = dict(environment, DEVKEY_SIGNING_KEYCHAIN=str(path))
    with subprocess.Popen([observer, "wait-signing-review", "25", "--recheck"], env=env,
                          stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as cli:
        first = json.loads(cli.stdout.readline())
        assert first["recheckSeconds"] == 15 and first["recheckStartedMs"] is None
        if first["lastSample"] is None or first["lastSample"]["screen"] != "noLockSignal":
            cli.terminate()
            cli.wait(timeout=5)
            print("Skipped actual file relock during recheck because no clear console was available.")
            return
        assert first["event"] == "waitingForReview"
        armed = json.loads(cli.stdout.readline())
        assert armed["event"] == "rechecking" and armed["recheckStartedMs"] >= 2000
        security("lock-keychain", str(path))
        out, err = cli.communicate(timeout=15)
        assert cli.returncode == 2 and not err and os.fsencode(path) not in out
        last = json.loads(out)
        assert last["event"] == "recheckFailed" and last["recheckStartedMs"] == armed["recheckStartedMs"]
        assert last["lastSample"]["screen"] == "noLockSignal"
        assert last["lastSample"]["signingKeychain"] == "locked"
        assert last["signingTested"] is last["uiTested"] is last["resumeAllowed"] is False
        release()
    assert settings() == before
    print("Verified an actual signing file relock during joint review on an empty macOS fixture.")


def check_lock_during_build(path):
    # Only the test controls this disposable empty file. Neither observer
    # nor Codex is given the password, a signing identity or a command.
    before = settings()
    env = dict(environment, DEVKEY_SIGNING_KEYCHAIN=str(path))
    with subprocess.Popen([observer, "watch-signing", "20"], env=env, stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE) as cli:
        first = json.loads(cli.stdout.readline())
        assert first["event"] == "watching" and first["lastSample"]["signingKeychain"] == "unlocked"
        security("lock-keychain", str(path))
        out, err = cli.communicate(timeout=25)
        assert cli.returncode == 2 and not err and os.fsencode(path) not in out
        rows = [json.loads(line) for line in out.splitlines()]
        assert all(row["event"] == "screenChanged" for row in rows[:-1])
        assert rows[-1]["event"] == "keychainLocked"
        assert rows[-1]["lastSample"]["signingKeychain"] == "locked"
        assert rows[-1]["lastSample"]["elapsedMs"] > first["lastSample"]["elapsedMs"]
        assert all(row["signingTested"] is row["uiTested"] is row["resumeAllowed"] is False
                   for row in [first, *rows])
    assert settings() == before, "signing watch changed default or search list"
    print("Verified live signing-keychain lock observation on an empty macOS fixture.")


def check_wait(path, release):
    before = settings()
    script = Path(__file__).with_name("check-desktop-mcp.py")
    fixture = dict(environment, DEVKEY_FIXTURE_CHAIN=str(path), DEVKEY_FIXTURE_STATUS="locked",
                   DEVKEY_FIXTURE_WAIT="empty-file")
    env = dict(environment, DEVKEY_SIGNING_KEYCHAIN=str(path))
    timeout = subprocess.run([observer, "wait-signing", "10"], env=env, stdin=subprocess.DEVNULL,
                             capture_output=True, timeout=20)
    assert timeout.returncode == 1 and not timeout.stdout and "超时" in timeout.stderr.decode()
    assert os.fsencode(path) not in timeout.stderr
    with subprocess.Popen([sys.executable, "-I", script, observer, "--codex", "--signing"],
                          env=fixture, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True) as child:
        assert child.stdout.readline().strip() == "Waiting for empty fixture"
        screen = subprocess.run([observer, "screen-status"], env=env, capture_output=True,
                                check=True, timeout=5)
        initial = json.loads(screen.stdout)["screen"]
        with (subprocess.Popen([observer, "wait-signing", "20"], env=env, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE) as cli,
              subprocess.Popen([observer, "wait-signing-review", "10"], env=env, stdin=subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE) as review):
            first_line = review.stdout.readline()
            assert os.fsencode(path) not in first_line
            first = json.loads(first_line)
            if initial == "unknown":
                assert first["event"] == "interrupted" and first["lastSample"] is None
            else:
                assert first["event"] == "waitingForReview" and first["keychainLockObserved"]
                assert first["lastSample"]["signingKeychain"] == "locked"
            time.sleep(1)
            assert cli.poll() is None and child.poll() is None
            start = time.monotonic()
            release()
            result, errors = cli.communicate(timeout=25)
            assert time.monotonic() - start >= 2 and not errors and cli.returncode == 0
            assert json.loads(result) == {
                "signingKeychain": "unlocked", "signingTested": False, "resumeAllowed": False}
            rest, err = review.communicate(timeout=15)
            assert not err and os.fsencode(path) not in rest
            if initial == "unknown":
                assert not rest and review.returncode == 3
                print("Verified refusal of joint CLI review without an owned console")
            else:
                rows = [json.loads(line) for line in rest.splitlines()]
                last = rows[-1]
                assert all(row["event"] == "sampleChanged" for row in rows[:-1])
                assert all(row["resumeAllowed"] is False for row in [first, *rows])
                assert last["keychainLockObserved"] and last["lastSample"]["signingKeychain"] == "unlocked"
                if initial == "noLockSignal":
                    assert review.returncode == 0 and last["event"] == "reviewRequired"
                    assert last["lastSample"]["elapsedMs"] - rows[0]["lastSample"]["elapsedMs"] >= 2000
                else:
                    assert review.returncode == 4 and last["event"] == "timeout"
                print("Verified joint CLI review after release of the empty test file", last["event"])
        output, _ = child.communicate(timeout=35)
        assert child.returncode == 0 and "Verified one signing wait via Codex" in output
    assert settings() == before, "wait changed default or search list"
    print("Verified timeout and owner-driven signing keychain wait via archived CLI and Codex.")


def check_identity_wait(path, release):
    before = settings()
    script = Path(__file__).with_name("check-desktop-mcp.py")
    fixture = dict(environment, DEVKEY_FIXTURE_CHAIN=str(path), DEVKEY_FIXTURE_STATUS="locked",
                   DEVKEY_FIXTURE_WAIT="empty-file")
    env = dict(environment, DEVKEY_SIGNING_KEYCHAIN=str(path),
               DEVKEY_MAC_IDENTITY="Developer ID Application: PRIVATE_FIXTURE (TESTTEAM01)")
    with subprocess.Popen([sys.executable, "-I", script, probe, "--codex", "--build-ios", "--identity-wait"],
                          env=fixture, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True) as child:
        assert child.stdout.readline().strip() == "Waiting for empty signing file"
        with subprocess.Popen([probe, "wait", "mac"], env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as cli:
            # The empty file is still locked beyond the two-second stable period.
            time.sleep(3)
            assert child.poll() is None and cli.poll() is None
            start = time.monotonic()
            release()
            out, err = cli.communicate(timeout=40)
            assert time.monotonic() - start >= 2 and not err and cli.returncode == 2
            assert json.loads(out) == dict(target="mac", wait="stable", signingKeychain="unlocked",
                                           identity="missing", signingTested=False, resumeAllowed=False)
        output, _ = child.communicate(timeout=40)
        assert child.returncode == 0 and "Verified one identity lookup after wait through Codex" in output
    assert settings() == before, "identity wait changed default or search list"
    print("Verified archived CLI and Codex identity wait on a disposable empty macOS keychain.")


def check_build_review(path):
    before = settings()
    status = subprocess.run([observer, "screen-status"], env=environment, stdin=subprocess.DEVNULL,
                            capture_output=True, check=True, timeout=10)
    screen = json.loads(status.stdout)["screen"]
    assert screen in ("locked", "noLockSignal", "unknown")
    # Never wait for a person on a locked runner. In that case exercise
    # rejection of an absent fixture instead of waiting out 120 seconds.
    chain = path.with_name("missing.keychain-db") if screen == "locked" else path
    fixture = dict(environment, DEVKEY_FIXTURE_CHAIN=str(chain), DEVKEY_FIXTURE_SCREEN=screen)
    script = Path(__file__).with_name("check-desktop-mcp.py")
    subprocess.run([sys.executable, "-I", script, probe, "--codex", "--build-ios", "--build-review"],
                   env=fixture, stdin=subprocess.DEVNULL, check=True, timeout=75)
    cli = subprocess.run([probe, "wait-review", "mac"], stdin=subprocess.DEVNULL,
                         env=dict(environment, DEVKEY_SIGNING_KEYCHAIN=str(chain),
                                  DEVKEY_MAC_IDENTITY="Apple Development: PRIVATE_CANARY"),
                         capture_output=True, timeout=45)
    assert cli.returncode == 2 and not cli.stderr and b"PRIVATE" not in cli.stdout
    data = json.loads(cli.stdout)
    assert data["target"] == "mac" and not data["resumeAllowed"]
    assert data["wait"] == ("stable" if screen == "noLockSignal" else "interrupted")
    assert data["identity"] == ("missing" if screen == "noLockSignal" else "notChecked")
    assert settings() == before, "build review changed default or search list"
    print("Verified archived build review CLI", data["wait"])


# Check the three default-file Codex entry points on the disposable host with an invalid
# label, without listing identities or changing the default/search list.
before = settings()
script = Path(__file__).with_name("check-desktop-mcp.py")
for options in [["--build-mac"], ["--build-ios", "--build-review"], ["--build-mac", "--identity-wait"]]:
    subprocess.run([sys.executable, "-I", script, probe, "--codex", "--default-build", *options],
                   env=environment, stdin=subprocess.DEVNULL, check=True, timeout=70)
    assert settings() == before
for mode in ["diagnose", "wait", "wait-review", "mcp", "mcp-wait", "mcp-wait-review"]:
    result = subprocess.run([probe, mode, "mac", "--default-file"],
                            env=dict(environment, DEVKEY_SIGNING_KEYCHAIN="PRIVATE_CANARY"),
                            input=b"", capture_output=True, timeout=5)
    assert result.returncode == 1 and not result.stdout and b"PRIVATE" not in result.stderr

for args in [[], ["wait-review"], ["mac", "--default-file"], ["wait", "mac", "--default-file", "--default-file"],
             ["mcp-wait", "ios", "--default-file", "PRIVATE_CANARY"], ["diagnose","mac","--default-file","PRIVATE_CANARY"], ["mcp-wait-review"], ["wait-review", "ios", "PRIVATE_CANARY"],
             ["mcp-wait-review", "mac", "PRIVATE_CANARY"], ["wait"], ["mcp-wait"], ["wait", "ios", "PRIVATE_CANARY"],
             ["mcp-wait", "mac", "PRIVATE_CANARY"], ["mcp"], ["diagnose"], ["mcp", "mac", "PRIVATE_CANARY"],
             ["diagnose", "ios", "PRIVATE_CANARY"], ["mcp", "PRIVATE_CANARY"], ["mac", "PRIVATE_CANARY"], ["ios", "PRIVATE_CANARY"], ["PRIVATE_CANARY"]]:
    result = subprocess.run([probe, *args], env=environment, input=b"", capture_output=True, timeout=5)
    assert result.returncode == 1 and not result.stdout
    assert b"--help" in result.stderr and b"PRIVATE_CANARY" not in result.stderr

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
        check_codesign_failure(path)
        # Only change the new disposable empty fixture. The shipped tool
        # has no setter. Verify both disabled and distinct nondefault values.
        for sleep, timer in [(False, False), (True, False), (False, True), (True, True)]:
            flags = (["-l"] if sleep else []) + (["-u", "-t", "3671"] if timer else [])
            security("set-keychain-settings", *flags, str(path))
            check_policy(dict(environment, DEVKEY_SIGNING_KEYCHAIN=str(path)), "unlocked", timer, sleep)
        check(path, "unlocked")
        check_build_hint(path, "unlocked")
        check_release(path, locked=False)
        check_relock_during_review(path, lambda: security("unlock-keychain", "-p", password, str(path)))
        check_lock_during_build(path)
        check(path, "locked")
        check_build_hint(path, "locked")
        check_release(path, locked=True)
        check_codex(path, "locked")
        check(path, "locked")
        check_wait(path, lambda: security("unlock-keychain", "-p", password, str(path)))
        security("lock-keychain", str(path))
        check_identity_wait(path, lambda: security("unlock-keychain", "-p", password, str(path)))
        check(path, "unlocked")
        check_codex(path, "unlocked")
        check_build_review(path)
    finally:
        security("delete-keychain", str(path))
