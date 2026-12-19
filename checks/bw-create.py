"""Drive the signed Mac helper through a private terminal and a synthetic CLI."""
import errno
import hashlib
import json
import os
from pathlib import Path
import pty
import select
import sys
import tempfile
import time

fixture = Path(__file__).resolve().parents[1] / "devkey/src/scan/project/vault/bw/create/fixture.py"
user = "1194ff34-5ab1-4000-8093-c64fbbd2b359"
folder = "62b0293a-f456-475f-ac46-0b08b26c801a"
config = dict(backend="bitwarden", project="example-devkey", vault="Demo Vault",
              providers={"Example (Test)": {"fields": ["DEMO_TEST"]}})
answers = [b"READ 6c801a", b"CREATE example-devkey-dev.DEMO_TEST 6c801a",
           b"SYNTHETIC_ONLY", b"SYNTHETIC_ONLY"]


def drive(helper, home, digest, replies, success=False, recover=False):
    action = "bw-recover" if recover else "bw-create"
    args = [str(helper), "vault", action, "dev", "DEMO_TEST", user, folder, digest]
    env = dict(HOME=str(home), BW_SESSION="FAKE_SESSION", PATH="/usr/bin:/bin", NODE_OPTIONS="BAD")
    pid, master = pty.fork()
    if pid == 0:
        try:
            os.chdir(home / "project")
            os.execve(helper, args, env)
        finally:
            os._exit(127)
    try:
        output = bytearray()
        cursor = 0
        deadline = time.monotonic() + 90
        while True:
            assert time.monotonic() < deadline and len(output) < 65536
            if not select.select([master], [], [], 1)[0]:
                continue
            try:
                block = os.read(master, 8192)
            except OSError as err:
                if err.errno == errno.EIO:
                    break
                raise
            if not block:
                break
            output.extend(block)
            if output.count(b"(hidden): ") > cursor:
                assert cursor < len(replies), "unexpected prompt"
                os.write(master, replies[cursor] + b"\n")
                cursor += 1
        _, status = os.waitpid(pid, 0)
        pid = None
        assert cursor == len(replies)
        assert os.WIFEXITED(status) and os.WEXITSTATUS(status) == (0 if success else 1)
        assert not any(k in output for k in [b"FAKE_SESSION", b"PRIVATE_DIAGNOSTIC", b"SYNTHETIC_ONLY"])
        lines = [json.loads(l) for l in output.splitlines() if l.startswith(b"{")]
        if success:
            assert lines == [dict(backend="bitwarden", submitted=not recover,
                                  recovered=recover, receiptVerified=True,
                                  fieldMetadataVerified=True, valueVerified=False)]
        else:
            assert not lines
    finally:
        if pid:
            os.kill(pid, 9)
            os.waitpid(pid, 0)
        os.close(master)


def check(helper, home, mode):
    folder = home / ".local/bin"
    folder.mkdir(parents=True)
    for p in [folder, folder.parent]:
        p.chmod(0o700)
    exe = folder / "bw"
    exe.write_bytes(fixture.read_bytes())
    exe.chmod(0o700)
    sha = hashlib.sha256(exe.read_bytes()).hexdigest()
    project = home / "project"
    project.mkdir(mode=0o700)
    (project / "shipkey.json").write_text(json.dumps(config))
    record = folder.parent / "devkey-bw-create.pending"
    (home / "mode").write_text(mode)
    if mode == "cancel":
        drive(helper, home, sha, [answers[0], b"cancel"])
    elif mode == "archived":
        drive(helper, home, sha, answers[:1])
    else:
        drive(helper, home, sha, answers, success=mode == "ok")
    if mode == "lost":
        assert record.is_file()
        drive(helper, home, sha, answers[:1])
        drive(helper, home, sha, answers[:1], success=True, recover=True)
    assert not record.exists()
    assert sorted(x.name for x in project.iterdir()) == ["shipkey.json"]
    calls = (home / "calls").read_text()
    assert calls.splitlines().count("create item") == int(mode in ("ok", "lost"))
    assert "SYNTHETIC_ONLY" not in calls


if __name__ == "__main__":
    if not __debug__ or sys.platform != "darwin" or os.geteuid() == 0 or len(sys.argv) != 2:
        sys.exit("Run on a Mac as a regular user: python3 -I checks/bw-create.py HELPER")
    for mode in ("cancel", "archived", "ok", "lost"):
        with tempfile.TemporaryDirectory() as temp:
            check(Path(sys.argv[1]).resolve(strict=True), Path(temp).resolve(), mode)
    print("Verified Bitwarden Mac hidden input, cancellation, archive conflict, create and read-only recovery.")
