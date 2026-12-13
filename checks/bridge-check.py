"""Check HTTP routing against two disposable preview authorities, without DNS or a phone."""
import base64
from contextlib import ExitStack, contextmanager
import http.client
from http.server import HTTPServer, BaseHTTPRequestHandler
import json
import os
from pathlib import Path
import runpy
import select
import subprocess
import sys
import tempfile
import threading
import time


@contextmanager
def child(helper, home, *args):
    process = subprocess.Popen([helper, *args], cwd=home, env=dict(HOME=str(home)),
                               stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                               stderr=subprocess.DEVNULL)
    try:
        yield process
    finally:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        process.stdout.close()


def verify(helper, root):
    public_point = runpy.run_path(str(Path(__file__).resolve().parents[1] /
                                      ".github/kit/check-policy.py"))["public_point"]

    def call(home, *args):
        return subprocess.run([helper, *args], cwd=home, env=dict(HOME=str(home)),
                              capture_output=True, stdin=subprocess.DEVNULL, timeout=20)

    def launch(home, stack):
        home.mkdir(mode=0o700)
        keys = ".".join(base64.b64encode(public_point()).decode() for _ in range(2))
        assert call(home, "init", "CANARY", keys).returncode == 0
        daemon = stack.enter_context(child(helper, home, "serve"))
        deadline = time.monotonic() + 10
        while not (home / ".devkey/control.sock").exists():
            assert daemon.poll() is None and time.monotonic() < deadline
            time.sleep(0.05)
        bridge = stack.enter_context(child(helper, home, "bridge", "0"))
        assert select.select([bridge.stdout], [], [], 10)[0]
        addr, port = bridge.stdout.readline().decode().strip().split(":")
        assert addr == "127.0.0.1" and 1024 <= int(port) <= 65535
        return int(port)

    first = root / "a"
    second = root / "b"
    reports = []

    def check(port, status, host=None):
        args = ["--https", host] if host else ["--local-port", str(port)]
        output = call(first, "bridge-check", *args)
        assert output.returncode == (0 if status == "verified" else 1)
        assert b"CANARY" not in output.stderr + output.stdout and str(root).encode() not in output.stderr + output.stdout
        assert json.loads(output.stdout) == dict(version=1, preview=True, status=status,
                                               route="https" if host else "local", lastInboxSeconds=None)
        reports.append(status)

    with ExitStack() as stack:
        port = launch(first, stack)
        other = launch(second, stack)
        original = call(first, "status").stdout
        before = {file: file.read_bytes() for file in (first / ".devkey").iterdir() if file.is_file()}
        check(port, "verified")
        check(other, "unverified")
        for host in ["CANARY.test/a", "https://CANARY.test", "u@CANARY.test", "127.0.0.1", "CANARY.test:443"]:
            check(None, "invalidHost", host)
        # Keep the exact request and encrypted response from one successful round trip.
        requests, saved = [], []

        class Relay(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                assert self.path == "/devkey/v2" and self.headers["Content-Type"] == "application/json"
                body = self.rfile.read(int(self.headers["Content-Length"]))
                assert list(json.loads(body)) == ["noise"] and b"CANARY" not in body
                requests.append(body)
                if len(requests) == 1:
                    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=4)
                    try:
                        for status in (200, 403):
                            conn.request("POST", self.path, body, {"Content-Type": "application/json"})
                            response = conn.getresponse()
                            assert response.status == status
                            raw = response.read()
                            if status == 200:
                                assert list(json.loads(raw)) == ["noise"]
                                saved.append(raw)
                    finally:
                        conn.close()
                # A stale valid response, then a redirect to the correct port.
                redirect = len(requests) == 3
                self.send_response(307 if redirect else 200)
                if redirect:
                    self.send_header("Location", f"http://127.0.0.1:{port}/devkey/v2")
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(saved[0])))
                self.end_headers()
                self.wfile.write(saved[0])

        with HTTPServer(("127.0.0.1", 0), Relay) as server:
            worker = threading.Thread(target=server.serve_forever, daemon=True)
            worker.start()
            try:
                for status in ("verified", "unverified", "unverified"):
                    check(server.server_port, status)
            finally:
                server.shutdown()
                worker.join(5)
        assert len(set(requests)) == 3 and len(saved) == 1
        assert original == call(first, "status").stdout
        assert before == {file: file.read_bytes() for file in (first / ".devkey").iterdir() if file.is_file()}
        assert not json.loads(call(second, "status").stdout)["grants"]
        assert call(first, "stop").returncode == 0
        check(port, "stopped")
        assert call(first, "revoke-phone", json.loads(original)["phoneId"]).returncode == 0
        check(port, "phoneRevoked")
    check(port, "serviceUnavailable")
    assert len(reports) == 13 and reports.count("verified") == 2


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 2:
        sys.exit("Run as a regular user with a compiled helper path.")
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="dk-bridge-") as folder:
        verify(Path(sys.argv[1]).resolve(strict=True), Path(folder))
    print("Verified 13 phone bridge checks with two isolated Macs, replay and redirect refusal, unchanged state.")
