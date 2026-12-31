"""Example stdlib client for devkey-ui-steps. Supply trusted, short synchronous steps.

Only the operator may enable review, in a private controlling terminal. No
screenshots, input or recording during authentication. Never retry on an error.
"""
import os
from pathlib import Path
import re
import select
import subprocess
import time


class Stopped(RuntimeError):
    """The test must stop. An issued action can already have had effects."""


def _read(proc, seconds):
    deadline = time.monotonic() + seconds
    data = bytearray()
    while len(data) < 64:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([proc.stdout], [], [], remaining)[0]:
            raise Stopped("observer timeout")
        part = os.read(proc.stdout.fileno(), 1)
        if not part:
            raise Stopped("observer ended")
        if part == b"\n":
            text = data.decode("ascii")
            if re.fullmatch(r"stop [0-9]+ (Initial|Before|After) (Local|Second) [A-Za-z]+", text):
                raise Stopped(text)
            return text
        data.extend(part)
    raise Stopped("oversized response")


def _tag(frame, verb, step):
    match = re.fullmatch(rf"{verb} {step} ([A-F0-9]{{16}})", frame)
    if not match:
        raise Stopped(f"expected {verb} for step {step}")
    return match[1]


def _review(proc, frame, number, phase, enabled):
    if not enabled or not re.fullmatch(
            rf"pause {number} {phase} (Local|Second) (Locked|PreviouslyLocked)", frame):
        raise Stopped(f"unexpected interruption at {number}")
    if _read(proc, 125) != f"reviewed {number} {phase}":
        raise Stopped("review incomplete")


def run_steps(actions, *, pair=False, review=False, report=None):
    """Optionally create a new private JSONL report. Never use it for replay."""
    plan = tuple(actions)
    if not 1 <= len(plan) <= 100 or not all(map(callable, plan)):
        raise ValueError("provide 1 to 100 callbacks")
    if type(pair) is not bool or type(review) is not bool:
        raise ValueError("pair and review must be explicit booleans")
    tool = Path(__file__).resolve(strict=True).with_name("devkey-ui-steps")
    args = [tool, "pair" if pair else "local", str(len(plan))]
    if review:
        args.append("--review")
    if report is not None:
        path = Path(report)
        if not path.is_absolute():
            raise ValueError("report requires an absolute path in a private directory")
        args.extend(["--report", path])
    env = {k: os.environ[k] for k in ("SSH_AUTH_SOCK",) if pair and k in os.environ}
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          bufsize=0, env=env) as proc:
        try:
            for number, action in enumerate(plan, 1):
                while True:
                    ready = _tag(_read(proc, 15), "ready", number)
                    start, wall = time.monotonic(), time.time()
                    proc.stdin.write(f"check {number} {ready}\n".encode())
                    frame = _read(proc, 4)
                    if frame.startswith("pause "):
                        _review(proc, frame, number, "Before", review)
                        continue  # No action has been issued for this number.
                    tag = _tag(frame, "begin", number)
                    if (proc.poll() is not None or time.monotonic() - start >= 1
                            or not 0 <= time.time() - wall < 1):
                        raise Stopped("stale pre-check")
                    break
                if action() is not True:
                    raise Stopped(f"action {number} did not confirm success")
                proc.stdin.write(f"ok {number} {tag}\n".encode())
                frame = _read(proc, 4)
                if frame.startswith("pause "):
                    _review(proc, frame, number, "After", review)
                    frame = _read(proc, 4)
                if frame != f"done {number}":
                    raise Stopped(f"unconfirmed step {number}")
            if _read(proc, 4) != f"complete {len(plan)}" or proc.wait(timeout=4) != 0:
                raise Stopped("incomplete run")
            return len(plan)
        finally:
            if proc.poll() is None:
                proc.stdin.close()
                try:
                    proc.wait(timeout=1)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
