"""Exercise a real isolated authority, bridge restart and loss of the default port."""
import base64
import json
import os
from pathlib import Path
import runpy
import select
import socket
import stat
import subprocess
import sys
import tempfile
import time

base = Path(__file__).resolve().parents[1]
child = runpy.run_path(str(base / "checks/bridge-check.py"))["child"]
point = runpy.run_path(str(base / ".github/kit/check-policy.py"))["public_point"]
helper = Path(sys.argv[1]).resolve(strict=True)


def call(*args, ok=True):
    reply = subprocess.run([helper, *args], cwd=home, env={"HOME": str(home)}, timeout=18,
                           capture_output=True, stdin=subprocess.DEVNULL)
    assert (reply.returncode == 0) == ok, (args[0], reply.returncode)
    return reply.stdout


def check(expected):
    status = json.loads(call("bridge-check", "--private", ok=expected == "verified"))
    assert status == {"version": 1, "preview": True, "route": "private", "status": expected,
                      "lastInboxSeconds": None}, status


def ready(process):
    assert select.select([process.stdout], [], [], 10)[0]
    assert process.stdout.readline().strip() == b"127.0.0.1:8791"
    assert stat.S_ISSOCK(origin.lstat().st_mode)
    assert origin.lstat().st_mode & 0o7777 == 0o600
    assert origin.parent.lstat().st_mode & 0o7777 == 0o700
    assert not (origin.parent / "system.sock").exists()


if not __debug__ or os.geteuid() == 0:
    sys.exit("Use an isolated temporary home and regular user.")
with tempfile.TemporaryDirectory(dir="/tmp", prefix="dk-unix-") as directory:
    home = Path(directory)
    origin = home / ".devkey-bridge/preview.sock"
    keys = ".".join(base64.b64encode(point()).decode() for _ in range(2))
    call("init", "PrivateProbe", keys)
    with child(helper, home, "serve") as service:
        deadline = time.monotonic() + 10
        while not (home / ".devkey/control.sock").exists():
            assert service.poll() is None and time.monotonic() < deadline
            time.sleep(0.05)
        before = call("status")
        check("unverified")
        assert not origin.parent.exists()
        with child(helper, home, "bridge") as process:
            ready(process)
            check("verified")
            assert json.loads(call("bridge-check"))["status"] == "verified"
            with socket.socket(socket.AF_UNIX) as peer:
                peer.settimeout(3)
                peer.connect(str(origin))
                peer.sendall(b"POST /devkey/v2 HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n"
                             b"Content-Length: 16\r\nConnection: close\r\n\r\n" + b'{"kind":"stop"} ')
                assert peer.recv(128).startswith(b"HTTP/1.1 422 ")
            assert before == call("status")
        # Another process taking the old TCP address must receive no request.
        with socket.socket() as unrelated:
            unrelated.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            unrelated.bind(("127.0.0.1", 8791))
            unrelated.listen(1)
            check("unverified")
            assert not select.select([unrelated], [], [], 0.2)[0]
        with child(helper, home, "bridge") as replacement:
            ready(replacement)
            check("verified")
            assert before == call("status")
            call("stop")
            check("stopped")
        origin.unlink(missing_ok=True)
        origin.write_text("keep")
        call("bridge", ok=False)
        assert origin.read_text() == "keep"
print("Verified private bridge encryption, restart, refusal after stop and no TCP fallback.")
