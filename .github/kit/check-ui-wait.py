"""Test the built wait-local CLI in a private directory with a synthetic observer.
Never connect to a network, inspect a real desktop, or invoke the SSH mode.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def serve():
    assert sys.argv[1:] == ["mcp", "--screen-watch"]
    assert "DEVKEY_WAIT_CANARY" not in os.environ
    case = Path(__file__).with_name("case").read_text()
    count = 0
    for line in sys.stdin:
        request = json.loads(line)
        if request["method"] == "notifications/initialized":
            continue
        if request["method"] == "initialize":
            result = dict(protocolVersion="2025-06-18", serverInfo=dict(name="devkey-desktop"),
                          capabilities=dict(tools={}))
        else:
            assert request["method"] == "tools/call"
            assert request["params"] == dict(name="get_screen_status", arguments={})
            first = count == 0
            locked = first and case != "clear"
            interval = "firstCheck" if first else "sampled"
            if not first and case == "gap":
                interval = "interrupted"
            if not first and case == "bad":
                print("INVALID_PRIVATE_REPLY", flush=True)
                return
            snap = dict(screen="locked" if locked else "noLockSignal", interval=interval,
                        lockObserved=count == 1, uiTested=False, resumeAllowed=False)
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
    for case, status, event in [
        ("clear", 2, "noInitialLock"), ("gap", 3, "observerFailed"),
        ("bad", 3, "observerFailed"), ("stable", 0, "reviewRequired"),
    ]:
        (root / "case").write_text(case)
        run = subprocess.run([program, "wait-local"], timeout=15, capture_output=True,
                             env={**os.environ, "DEVKEY_WAIT_CANARY": "private"})
        assert run.returncode == status, (case, run.returncode)
        assert b"PRIVATE" not in run.stdout + run.stderr
        events = [json.loads(line) for line in run.stdout.splitlines()]
        assert events.pop() == dict(event=event, **flags)
        expected = [] if case == "clear" else ["locked"]
        if case == "stable":
            expected += ["previouslyLocked", "noLockSignal"]
        assert events == [dict(event="observing", local=value, second=None, **flags)
                          for value in expected]
    print("Verified wait-local CLI with lock clearance, no initial lock, coverage loss and malformed input.")


if Path(__file__).name == "devkey-lock-check":
    serve()
else:
    with tempfile.TemporaryDirectory() as tmp:
        check(Path(tmp), Path(sys.argv[1]).resolve(strict=True))
