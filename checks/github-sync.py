"""Verify one synthetic Actions write with gh and a temporary loopback TLS server.
Linux only. No accounts, GitHub tokens or access to a vault are required.
"""
import base64
import ctypes as c
import ctypes.util
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import shutil
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread


def verify(root):
    binary = Path(shutil.which("gh")).resolve(strict=True)
    sodium = c.CDLL(ctypes.util.find_library("sodium") or "libsodium.so")
    assert sodium.sodium_init() >= 0
    pk, sk = c.create_string_buffer(32), c.create_string_buffer(32)
    assert sodium.crypto_box_keypair(pk, sk) == 0
    repo = "/api/v3/repos/owner/repository"
    endpoint = repo + "/actions/secrets"
    account = dict(login="owner", id=17, type="User")
    metadata = dict(id=42, owner=account, full_name="owner/repository", private=True,
                    visibility="private", permissions=dict(admin=True), fork=False,
                    disabled=False, archived=False)
    submitted, requests = [], []
    synthetic = b"SYNTHETIC_OLD_42"

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def reply(self, data, status=200):
            body = json.dumps(data).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            requests.append(self.path)
            if self.path == "/api/v3/user":
                self.reply(account)
            elif self.path == repo:
                self.reply(metadata)
            elif self.path == endpoint + "?per_page=100":
                self.reply(dict(total_count=len(submitted), secrets=submitted))
            elif self.path == endpoint + "/public-key":
                self.reply(dict(key_id="1", key=base64.b64encode(pk.raw).decode()))
            else:
                self.send_error(404)

        def do_PUT(self):
            requests.append(self.path)
            assert self.path == endpoint + "/ALIAS" and not submitted
            size = int(self.headers["Content-Length"])
            assert 0 < size <= 1024
            raw = self.rfile.read(size)
            assert synthetic not in raw
            item = json.loads(raw)
            assert set(item) == {"key_id", "encrypted_value"} and item["key_id"] == "1"
            box = base64.b64decode(item["encrypted_value"], validate=True)
            assert len(box) == len(synthetic) + 48
            result = c.create_string_buffer(len(synthetic))
            assert sodium.crypto_box_seal_open(result, box, c.c_ulonglong(len(box)), pk, sk) == 0
            assert result.raw == synthetic
            submitted.append(dict(name="ALIAS", updated_at="2026-01-02T00:00:00Z"))
            self.reply({}, 201)

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        host = f"127.0.0.1:{server.server_port}"
        cert, key = root / "fixture.crt", root / "fixture.key"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                        "-days", "1", "-subj", "/CN=127.0.0.1",
                        "-addext", "subjectAltName=IP:127.0.0.1",
                        "-keyout", key, "-out", cert], check=True, capture_output=True)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(cert, key)
        server.socket = context.wrap_socket(server.socket, server_side=True)
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        env = {k: v for k, v in os.environ.items() if k in {"PATH", "HOME", "RUSTUP_HOME"}
               or k.startswith("CARGO_")}
        env.update(DEVKEY_TEST_GH_ROOT=str(root), DEVKEY_TEST_GH_HOST=host,
                   DEVKEY_TEST_GH_BINARY=str(binary),
                   DEVKEY_TEST_GH_SHA=hashlib.sha256(binary.read_bytes()).hexdigest())
        try:
            result = subprocess.run(["cargo", "test", "--offline", "--locked", "--manifest-path",
                                     "devkey/Cargo.toml", "--bin", "devkey", "github_sync_isolated_cli",
                                     "--", "--ignored", "--test-threads=1"], env=env, timeout=300)
        finally:
            server.shutdown()
            thread.join()
        obs = ["/api/v3/user", repo, endpoint + "?per_page=100"]
        assert requests == obs * 2 + [endpoint + "/public-key", endpoint + "/ALIAS"] + obs, requests
        assert result.returncode == 0 and len(submitted) == 1


if __name__ == "__main__":
    if not __debug__ or sys.platform != "linux" or os.geteuid() == 0:
        sys.exit("Run as a regular Linux user with assertions enabled.")
    with TemporaryDirectory() as tmp:
        verify(Path(tmp))
    print("Verified three metadata checks and one encrypted synthetic GitHub write over loopback.")
