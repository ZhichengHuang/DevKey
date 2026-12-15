"""Linux baseline for ShipKey 5f0f7d6 with Wrangler 4.173.1.
Run python3 -I SCRIPT BUN SHIPKEY WRANGLER. Only synthetic data on loopback.
This runs the unmodified upstream adapter. It is not a DevKey write feature.
"""
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread


def verify(root, mode):
    account = "0" * 32
    worker = f"/accounts/{account}/workers/scripts/demo-worker"
    secret = worker + "/secrets"
    received = []
    bun = Path(sys.argv[1]).resolve(strict=True)
    adapter = (Path(sys.argv[2]) / "src/targets/cloudflare.ts").read_bytes()
    assert hashlib.sha256(adapter).hexdigest() == "e0d317a013ef8e59c6d95f5b97036d60ec46b464bf092d1a58d0672a567aeae7"
    (root / "cloudflare.ts").write_bytes(adapter)
    cli = Path(sys.argv[3]).resolve(strict=True)
    assert json.loads((cli.parent.parent / 'package.json').read_bytes())["version"] == "4.173.1"
    (root / "wrangler").symlink_to(cli)
    (root / "node").symlink_to(Path(shutil.which("node")).resolve(strict=True))

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def reply(self, status, code=0):
            body = json.dumps(dict(success=not code, messages=[], result={},
                                   errors=[dict(code=code, message="fixture")] if code else [])).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_PUT(self):
            size = int(self.headers["Content-Length"])
            assert 0 < size < 32768
            raw = self.rfile.read(size)
            assert self.headers["Authorization"] == "Bearer fixture-only"
            received.append(self.path)
            if self.path == worker:
                assert b"export default" in raw and b"SYNTHETIC_TEST_ONLY" not in raw
            else:
                assert self.path == secret
                assert json.loads(raw) == dict(name="ALIAS", type="secret_text", text="SYNTHETIC_TEST_ONLY")
                if mode == "denied":
                    return self.reply(403, 10000)
                if mode == "missing" and len(received) == 1:
                    return self.reply(404, 10007)
            self.reply(200)

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        env = dict(PATH=str(root), HOME=str(root), WRANGLER_SEND_METRICS="false",
                   CLOUDFLARE_API_BASE_URL=f"http://127.0.0.1:{server.server_port}",
                   CLOUDFLARE_API_TOKEN="fixture-only", CLOUDFLARE_ACCOUNT_ID=account,
                   CI="true", NO_COLOR="1", WRANGLER_LOG="error")
        program = """
        import {CloudflareTarget} from "./cloudflare.ts";
        const result = await new CloudflareTarget().sync(
          [{name:"ALIAS", value:"SYNTHETIC_TEST_ONLY"}], "demo-worker");
        console.log(JSON.stringify([result.success, result.failed.map(s=>s.name)]));
        """
        try:
            output = subprocess.check_output([bun, "--no-env-file", "--no-install", "-e", program],
                                             env=env, cwd=root, timeout=60, stdin=subprocess.DEVNULL)
        finally:
            server.shutdown()
            thread.join()
    assert received == ([secret, worker, secret] if mode == "missing" else [secret]), received
    assert json.loads(output) == ([[],["ALIAS"]] if mode == "denied" else [["ALIAS"],[]])
    print(mode, "secret PUTs", received.count(secret), "script PUTs", received.count(worker))


if __name__ == "__main__":
    if not __debug__ or sys.platform != "linux" or os.geteuid() == 0 or len(sys.argv) != 4:
        sys.exit("Run python3 -I SCRIPT BUN SHIPKEY WRANGLER as a regular Linux user.")
    for mode in ("existing", "denied", "missing"):
        with TemporaryDirectory() as tmp:
            verify(Path(tmp), mode)
