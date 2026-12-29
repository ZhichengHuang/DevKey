"""Exercise only the inert terminal demonstration with a synthetic local observer."""
import errno
import os
from pathlib import Path
import pty
import re
import select
import shutil
import subprocess
import sys
import tempfile
import time

assert __debug__
demo = Path(sys.argv[1]).resolve(strict=True)
source = Path(__file__).with_name("check-ui-wait.py").read_text()


def check(root, case, live=False):
    command = "restart-live-local" if live else "restart-local"
    program = root / "devkey-ui-rehearse"
    shutil.copyfile(demo, program)
    program.chmod(0o700)
    helper = root / "devkey-lock-check"
    helper.write_text(f"#!{sys.executable} -I\n" + source)
    helper.chmod(0o700)
    (root / "case").write_text("restart-" + case)
    # Redirected input must not even launch a first observer.
    assert subprocess.run([program, command], input=b"START 1\n", capture_output=True,
                          timeout=5).returncode == 1
    assert not (root / "connections").exists()
    master, slave = pty.openpty()
    child = subprocess.Popen([program, command], stdin=slave, stderr=slave, stdout=slave)
    os.close(slave)
    output = bytearray()
    sent = False
    deadline = time.monotonic() + 35
    try:
        while time.monotonic() < deadline:
            if not select.select([master], [], [], 0.2)[0]:
                continue
            try:
                data = os.read(master, 4096)
            except OSError as exc:
                if exc.errno == errno.EIO:
                    break
                raise
            if not data:
                break
            output.extend(data)
            assert len(output) < 8192
            prompt = re.search(rb"(?m)^(START|DONE) 1 [A-F0-9]{8}(?=\r?\n)", output)
            if prompt and not sent:
                assert (root / "connections").read_text() == "open\n"
                assert prompt[1] == (b"DONE" if case == "after" else b"START")
                answer = prompt[0]
                if case == "wrong":
                    answer = answer.replace(b"START", b"DONE")
                if case == "while-typing":
                    (root / "relock").touch()
                else:
                    os.write(master, answer + b"\n")
                sent = True
        assert sent
        passed = case in ("before", "after")
        assert child.wait(timeout=3) == (0 if passed else 2), case
        assert (root / "connections").read_text() == "open\n" * (1 if live or case == "wrong" else 2)
        text = output.decode()
        assert re.findall(r"空步骤 (\d+) 开始", text) == (["1", "2", "3"] if passed else [])
        assert re.findall(r"空步骤 (\d+) 返回", text) == (["1", "2", "3"] if passed else [])
        assert ("新连接复查通过" in text) == (passed and not live)
        assert ("原连接复查通过" in text) == (passed and live)
        if case == "while-typing":
            assert "PreviouslyLocked" in text
        assert ("3 个空步骤结束" in text) == passed
    finally:
        os.close(master)
        if child.poll() is None:
            child.kill()
            child.wait()


for name in ["before", "after", "wrong", "relock"]:
    with tempfile.TemporaryDirectory() as directory:
        check(Path(directory), name)
print("Verified interactive dry-run restart, phase checks, relock refusal and no repeated steps.")

for name in ["before", "after", "wrong", "while-typing"]:
    with tempfile.TemporaryDirectory() as directory:
        check(Path(directory), name, live=True)
print("Verified a single observer through operator review, including relock before terminal input.")
