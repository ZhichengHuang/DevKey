"""Exercise only the Rust test binary with a synthetic Mac identity and no service."""
import errno
import fcntl
import json
import os
import pty
import select
import signal
import struct
import subprocess
import termios
import time

target = "pair::tests::interactive_fixture"
build = subprocess.check_output(["cargo", "test", "--locked", "--offline", "--no-run",
                                 "--manifest-path", "deploy/tunnel/Cargo.toml", "--message-format=json"])
program, = [row["executable"] for row in map(json.loads, build.splitlines()) if row.get("executable")]
start, end = b"\x1b[?1049h", b"\x1b[?1049l"


def test(case, **extra):
    env = dict(PATH="/usr/bin:/bin", TERM="xterm-256color", FIXTURE=case)
    env.update(extra)
    pid, master = pty.fork()
    if pid == 0:
        rows = 24 if case == "small" else 55
        fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", rows, 100, 0, 0))
        os.execve(program, [program, "--ignored", "--exact", target, "--nocapture"], env)
    output = bytearray()
    replied = False
    deadline = time.monotonic() + 10
    try:
        while True:
            assert time.monotonic() < deadline and len(output) < 32768
            if not select.select([master], [], [], 1)[0]:
                continue
            try:
                block = os.read(master, 8192)
            except OSError as error:
                if error.errno == errno.EIO:
                    break
                raise
            if not block:
                break
            output.extend(block)
            if b"Enter to hide" in output and not replied:
                os.write(master, b"\x03" if case == "interrupt" else b"\r")
                replied = True
        _, status = os.waitpid(pid, 0)
        pid = None
        assert status == 0 and b"1 passed" in output, case
        assert b"devkey-pair://" not in output
        if case in ("small", "blocked"):
            assert start not in output and b"example.org" not in output
        else:
            assert replied and output.index(start) < output.index(b"mac-test.example.org") < output.index(end)
            assert b"Fingerprint" in output and b"preview  Mac ID" in output
    finally:
        if pid:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
        os.close(master)


test("accept")
test("interrupt")
test("small")
for marker in ["SSH_TTY", "SSH_CLIENT", "SSH_CONNECTION", "CODEX_THREAD_ID", "CODEX_CI", "CI"]:
    test("blocked", **{marker: "fixture"})
test("blocked", TERM="dumb")
print("Verified 10 synthetic terminal pairing cases including Enter, Ctrl-C and blocked displays.")
