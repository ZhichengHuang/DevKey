"""Test the built wait-local, watch-local, follow-local, guard-local, guard-review-local and step-local commands in a private directory with a synthetic observer.
Never connect to a network, inspect a real desktop, or invoke the SSH mode.
"""
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import time


def serve():
    assert sys.argv[1:] == ["mcp", "--screen-watch"]
    assert "DEVKEY_WAIT_CANARY" not in os.environ
    case = Path(__file__).with_name("case").read_text()
    if case.startswith(("follow-", "step-", "guard-", "review-", "cycle-")):
        # A second observer would lose the original session binding.
        Path(__file__).with_name("once").touch(exist_ok=False)
    if case.startswith("restart-"):
        connections = Path(__file__).with_name("connections")
        with connections.open("a") as log:
            print("open", file=log)
        attempt = len(connections.read_text().splitlines())
        assert attempt <= 2
    count = 0
    for line in sys.stdin:
        request = json.loads(line)
        if request["method"] == "notifications/initialized":
            continue
        if request["method"] == "initialize":
            if case == "delayed-lock":
                # Join only after the faster peer has sampled a second lock.
                marker = Path(__file__).parent.parent / "early-relock" / "sampled"
                for _ in range(500):
                    if marker.exists():
                        break
                    time.sleep(0.01)
                assert marker.exists()
            if case == "slow":
                # Give the other process time to see a lock clear before
                # the first joint reading. Never contact another machine.
                time.sleep(1.25)
            result = dict(protocolVersion="2025-06-18", serverInfo=dict(name="devkey-desktop"),
                          capabilities=dict(tools={}))
        else:
            assert request["method"] == "tools/call"
            assert request["params"] == dict(name="get_screen_status", arguments={})
            first = count == 0
            locked = first and case in {"gap", "bad", "stable", "relock", "delayed-lock", "early-relock"}
            if case.startswith("watch-") and count == 2:
                if case == "watch-bad":
                    print("INVALID_PRIVATE_REPLY", flush=True)
                    return
                if case == "watch-eof":
                    return
                if case == "watch-lock":
                    # Prove the first heartbeat reached a pipe reader before
                    # the observer can respond to the next query.
                    gate = Path(__file__).with_name("read")
                    for _ in range(100):
                        if gate.exists():
                            break
                        time.sleep(0.01)
                    assert gate.exists()
                    locked = True
            interval = "firstCheck" if first else "sampled"
            if not first and case == "gap":
                interval = "interrupted"
            if not first and case in ("bad", "step-invalid"):
                print("INVALID_PRIVATE_REPLY", flush=True)
                return
            observed = count == 1 if not case.startswith("watch-") else count == 2 and case == "watch-past"
            if case.startswith("restart-"):
                # First action, before its creation or after it returned.
                boundary = 2 if case == "restart-after" else 1
                observed = count == boundary if attempt == 1 else case == "restart-relock" and count == 3
                if case == "restart-while-typing" and Path(__file__).with_name("relock").exists():
                    observed = True
            if case in ("fresh", "lost"):
                observed = False
                if case == "lost" and count == 2:
                    interval = "interrupted"
            if case.startswith("cycle-"):
                locked = count == 2
                observed = count == 3 or (case == "cycle-relock" and count == 5)
            if case == "late":
                observed = count == 3
            if case == "early-relock" and count == 3:
                Path(__file__).with_name("sampled").touch(exist_ok=False)
            if case in ("relock", "early-relock"):
                # The first interval includes the initial lock. A later
                # transient lock follows one completely clear interval.
                observed = count in (1, 3)
            if case == "cancel":
                Path(__file__).with_name("started").touch(exist_ok=False)
                time.sleep(10)
                return
            if case.startswith("guard-"):
                locked = (count, case) in {(1, "guard-before"), (3, "guard-lock")}
                observed = count == 2 and case == "guard-past"
                if count == 2 and case == "guard-eof":
                    return
            elif case == "step-eof":
                observed = False
                if count == 2:
                    return
            elif case in ("step-clear", "step-initial"):
                locked = first and case == "step-initial"
                observed = False
            elif case.startswith(("follow-", "step-", "review-")):
                at = 0 if case == "follow-initial" else 2
                if case.startswith("step-"):
                    at = 3 if case == "step-before" else 4
                if case == "review-before":
                    at = 1
                observed = count == at and case in ("follow-past", "step-after", "review-past")
                locked = count == at and not observed
                if count == at + 1:
                    gate = Path(__file__).with_name("paused")
                    for _ in range(80):
                        if gate.exists():
                            break
                        time.sleep(0.01)
                    assert gate.exists()
                    if case in ("follow-gap", "step-gap", "review-gap"):
                        interval = "interrupted"
                    if case == "follow-bad":
                        print("INVALID_PRIVATE_REPLY", flush=True)
                        return
                    if case == "follow-eof":
                        return
                if count == at + 3 and case == "follow-relock":
                    observed = True
            snap = dict(screen="locked" if locked else "noLockSignal", interval=interval,
                        lockObserved=observed, uiTested=False, resumeAllowed=False)
            result = dict(isError=False, structuredContent=snap, content=[
                dict(type="text", text=json.dumps(snap))
            ])
            count += 1
        print(json.dumps(dict(jsonrpc="2.0", id=request["id"], result=result)), flush=True)


def check(root, exe):
    program = root / "devkey-ui-rehearse"
    shutil.copyfile(exe, program)
    program.chmod(0o700)
    helper = root / "devkey-lock-check"
    helper.write_text(f"#!{sys.executable} -I\n" + Path(__file__).read_text())
    helper.chmod(0o700)
    flags = dict(uiTested=False, resumeAllowed=False)
    for case, status, event, reason in [
        ("fresh", 0, "reviewRequired", None),
        ("stable", 2, "lockObserved", "locked"),
        ("late", 2, "lockObserved", "previouslyLocked"),
        ("lost", 3, "observerFailed", "coverageLost"),
    ]:
        (root / "case").write_text(case)
        start = time.monotonic()
        run = subprocess.run([program, "recheck-local"], timeout=15, capture_output=True,
                             env={**os.environ, "DEVKEY_WAIT_CANARY": "private"})
        assert run.returncode == status and not run.stderr
        expected = dict(event=event, scope="local", check="afterReturn", **flags)
        if reason:
            expected.update(side="local", reason=reason)
        else:
            assert time.monotonic() - start >= 5
        assert json.loads(run.stdout) == expected
    print("Verified five-second return check, current and transient locks and lost coverage.")
    for case, status, event in [
        ("clear", 2, "noInitialLock"), ("gap", 3, "observerFailed"),
        ("bad", 3, "observerFailed"), ("stable", 0, "reviewRequired"),
        ("relock", 0, "reviewRequired"),
    ]:
        (root / "case").write_text(case)
        run = subprocess.run([program, "wait-local"], timeout=15, capture_output=True,
                             env={**os.environ, "DEVKEY_WAIT_CANARY": "private"})
        assert run.returncode == status, (case, run.returncode)
        assert b"PRIVATE" not in run.stdout + run.stderr
        events = [json.loads(line) for line in run.stdout.splitlines()]
        terminal = dict(event=event, **flags)
        if case != "clear":
            terminal.update(initial=dict(local="locked", second=None),
                            lockObserved=dict(local=True, second=None),
                            relockObserved=dict(local=case == "relock", second=None))
        assert events.pop() == terminal
        expected = [] if case == "clear" else ["locked"]
        if case in ("stable", "relock"):
            expected += ["previouslyLocked", "noLockSignal"] * (2 if case == "relock" else 1)
        assert events == [dict(event="observing", local=value, second=None, **flags)
                          for value in expected]
    print("Verified wait-local CLI with lock clearance, relock history, no initial lock, coverage loss and malformed input.")

    for case, status, event, reason in [
        ("stable", 2, "lockObserved", "locked"),
        ("watch-lock", 2, "lockObserved", "locked"),
        ("watch-past", 2, "lockObserved", "previouslyLocked"),
        ("watch-bad", 3, "observerFailed", "invalidReply"),
        ("watch-eof", 3, "observerFailed", "disconnected"),
    ]:
        (root / "case").write_text(case)
        with subprocess.Popen([program, "watch-local"], stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, env={**os.environ, "DEVKEY_WAIT_CANARY": "private"},
                              bufsize=0) as child:
            try:
                if case != "stable":
                    assert select.select([child.stdout], [], [], 8)[0], "missing heartbeat"
                    beat = child.stdout.readline(256)
                    assert json.loads(beat) == dict(event="watching", sequence=1, pair=False, **flags)
                    if case == "watch-lock":
                        (root / "read").touch()
                out, err = child.communicate(timeout=8)
            finally:
                if child.poll() is None:
                    child.kill()
        assert child.returncode == status and not err, (case, child.returncode)
        assert json.loads(out) == dict(event=event, sequence=1 if case == "stable" else 2,
                                       pair=False, side="local", reason=reason, **flags)
    print("Verified watch-local CLI heartbeat delivery, initial and transient locks, invalid replies and EOF.")


    for case, status, phase, event, reason in [
        ("guard-before", 2, "before", "lockObserved", "locked"),
        ("guard-lock", 2, "during", "lockObserved", "locked"),
        ("guard-past", 2, "during", "lockObserved", "previouslyLocked"),
        ("guard-eof", 3, "during", "observerFailed", "disconnected"),
        ("guard-clear", 0, None, "guardComplete", None),
    ]:
        (root / "once").unlink(missing_ok=True)
        (root / "case").write_text(case)
        run = subprocess.run([program, "guard-local"], timeout=15 if not status else 6,
                             capture_output=True, env={**os.environ, "DEVKEY_WAIT_CANARY": "private"})
        assert run.returncode == status and not run.stderr, (case, run.returncode)
        events = [json.loads(line) for line in run.stdout.splitlines()]
        if phase != "before":
            assert events.pop(0) == dict(event="guardStarted", pair=False, **flags)
        last = dict(event=event, pair=False, **flags)
        if phase:
            last.update(phase=phase, side="local", reason=reason)
        assert events == [last], case
    print("Verified guard-local cancellation during a pending wait, transport loss and final confirmation.")

    # The same process must drop its wait, notify the consumer and keep
    # the original observer alive through the review. A second launch fails.
    for case in ("review-before", "review-past", "review-gap"):
        for name in ("once", "paused"):
            (root / name).unlink(missing_ok=True)
        (root / "case").write_text(case)
        before = case == "review-before"
        failed = case == "review-gap"
        reason = "previouslyLocked" if case == "review-past" else "locked"
        fields = dict(pair=False, phase="before" if before else "during", **flags)
        with subprocess.Popen([program, "guard-review-local"], stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, env={**os.environ, "DEVKEY_WAIT_CANARY": "private"},
                              bufsize=0) as child:
            try:
                if not before:
                    assert select.select([child.stdout], [], [], 6)[0]
                    assert json.loads(child.stdout.readline(512)) == dict(event="guardStarted", pair=False, **flags)
                assert select.select([child.stdout], [], [], 6)[0]
                assert json.loads(child.stdout.readline(512)) == dict(
                    event="lockObserved", side="local", reason=reason, **fields)
                (root / "paused").touch()
                out, err = child.communicate(timeout=9)
            finally:
                if child.poll() is None:
                    child.kill()
        assert child.returncode == (3 if failed else 2) and not err, case
        expected = [dict(event="observing", local=reason, second=None, **fields)]
        if failed:
            expected.append(dict(event="observerFailed", side="local", reason="coverageLost", **fields))
        else:
            expected += [dict(event="observing", local="noLockSignal", second=None, **fields)] * 5
            expected.append(dict(event="reviewRequired", **fields))
        assert [json.loads(line) for line in out.splitlines()] == expected, case
    print("Verified guard-review-local cancellation, original connection, review and coverage loss.")

    for case, failure in [
        ("follow-initial", None), ("follow-past", None), ("follow-relock", None),
        ("follow-gap", "coverageLost"), ("follow-bad", "invalidReply"),
        ("follow-eof", "disconnected"),
        ("step-before", None), ("step-after", None), ("step-gap", "coverageLost"),
    ]:
        steps = case.startswith("step-")
        for name in ("once", "paused"):
            (root / name).unlink(missing_ok=True)
        (root / "case").write_text(case)
        with subprocess.Popen([program, "step-local" if steps else "follow-local"], stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, env={**os.environ, "DEVKEY_WAIT_CANARY": "private"},
                              bufsize=0) as child:
            try:
                frames = []
                while True:
                    assert select.select([child.stdout], [], [], 8)[0], "missing notice"
                    frame = json.loads(child.stdout.readline(512))
                    frames.append(frame)
                    if frame["event"] == "lockObserved":
                        (root / "paused").touch()
                        break
                    assert len(frames) == 1 and frame["event"] == ("stepConfirmed" if steps else "watching")
                out, err = child.communicate(timeout=12)
            finally:
                if child.poll() is None:
                    child.kill()
        assert child.returncode == (3 if failure else 2 if steps else 0) and not err, case
        frames += [json.loads(line) for line in out.splitlines()]
        reason = "previouslyLocked" if case in ("follow-past", "step-after") else "locked"
        expected = [] if case == "follow-initial" or steps else [dict(event="watching")]
        expected.append(dict(event="lockObserved", side="local", reason=reason))
        signals = [reason]
        if case == "follow-relock":
            signals += ["noLockSignal", "noLockSignal", "previouslyLocked"]
        if not failure:
            signals += ["noLockSignal"] * 5
        expected += [dict(event="observing", local=s, second=None) for s in signals]
        expected.append(dict(event="observerFailed", side="local", reason=failure)
                        if failure else dict(event="reviewRequired"))
        if steps:
            phase = "before" if case == "step-before" else "after"
            expected = [dict(event="stepConfirmed", step=1, completed=1)] + [
                dict(f, step=2, completed=1, phase=phase) for f in expected]
        assert frames == [dict(f, sequence=i, pair=False, **flags)
                          for i, f in enumerate(expected, 1)], case
    for case in ("step-initial", "step-clear"):
        (root / "once").unlink(missing_ok=True)
        (root / "case").write_text(case)
        run = subprocess.run([program, "step-local"], capture_output=True, timeout=40,
                             env={**os.environ, "DEVKEY_WAIT_CANARY": "private"})
        assert not run.stderr
        events = [json.loads(line) for line in run.stdout.splitlines()]
        if case == "step-initial":
            assert run.returncode == 3
            assert events == [dict(event="initialCheckFailed", step=0, completed=0, sequence=1,
                                   side="local", reason="locked", pair=False, **flags)]
        else:
            assert run.returncode == 0
            assert events == [
                dict(event="stepConfirmed", step=n, completed=n, sequence=n, pair=False, **flags)
                for n in range(1, 21)
            ] + [dict(event="rehearsalComplete", step=20, completed=20, sequence=21, pair=False, **flags)]
    print("Verified step-local initial refusal and twenty clear steps.")
    print("Verified step-local before and after stops, original pipe, completed count and no replay.")
    print("Verified follow-local single connection, prompt pause, relock, transient lock and lost coverage.")


if Path(__file__).name == "devkey-lock-check":
    serve()
else:
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp), Path(sys.argv[1]).resolve(strict=True))
