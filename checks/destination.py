"""Compare synthetic target inventories. Optional CLIs use isolated loopback fixtures."""
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
from pathlib import Path
import shutil
import ssl
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread


def cli_inventory(binary, root, rows, github=False):
    if github:
        expected = "/api/v3/repos/owner/repository/actions/secrets"
        payload = dict(total_count=len(rows), secrets=rows)
    else:
        expected = "/accounts/" + "0" * 32 + "/workers/scripts/demo-worker/secrets"
        payload = dict(success=True, errors=[], messages=[], result=rows)
    requests = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            route = self.path.split("?", 1)[0]
            requests.append(route)
            if route != expected:
                self.send_error(404)
                return
            body = json.dumps(payload).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with HTTPServer(("127.0.0.1", 0), Handler) as server:
        host = f"127.0.0.1:{server.server_port}"
        env = {"HOME": str(root), "CI": "true"}
        if github:
            # A temporary trust root only for this child. Never reuse a
            # developer account, personal configuration or trust settings.
            cert = root / "fixture.crt"
            key = root / "fixture.key"
            if not cert.exists():
                subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048",
                                "-nodes", "-days", "1", "-subj", "/CN=127.0.0.1",
                                "-addext", "subjectAltName=IP:127.0.0.1",
                                "-keyout", key, "-out", cert], check=True, capture_output=True)
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(cert, key)
            server.socket = context.wrap_socket(server.socket, server_side=True)
            args = ["secret", "list", "--repo", host + "/owner/repository", "--app", "actions", "--json", "name"]
            env.update(GH_HOST=host, GH_ENTERPRISE_TOKEN="fixture-only-no-access",
                       GH_NO_UPDATE_NOTIFIER="1", SSL_CERT_FILE=str(cert))
        else:
            args = ["secret", "list", "--name", "demo-worker", "--format", "json"]
            env.update(PATH=str(Path(shutil.which("node")).parent) + ":/usr/bin:/bin",
                       WRANGLER_SEND_METRICS="false", CLOUDFLARE_API_BASE_URL=f"http://{host}",
                       CLOUDFLARE_API_TOKEN="fixture-only-no-access", CLOUDFLARE_ACCOUNT_ID="0" * 32)
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            result = subprocess.run([binary, *args], cwd=root, capture_output=True,
                                    stdin=subprocess.DEVNULL, timeout=30, env=env)
        finally:
            server.shutdown()
            thread.join()
        assert result.returncode == 0 and requests == [expected]
        assert json.loads(result.stdout) == rows
        return result.stdout


def check(helper, worker_cli, github_cli, root):
    config = {
        "project": "demo", "vault": "Sample Vault",
        "providers": {"Sample (Test)": {"fields": ["DEMO_ONE", "DEMO_TWO"]}},
        "targets": {
            "github": {"owner/repository": {"ALIAS_ONE": "DEMO_ONE", "DEMO_TWO": "DEMO_TWO"}},
            "cloudflare": {"demo-worker": ["DEMO_TWO", "DEMO_ONE"]},
        },
    }
    active = root / "shipkey.json"
    active.write_text(json.dumps(config))
    active.chmod(0o600)
    original = active.read_bytes()

    def audit(kind, dest, stdin, ok):
        out = subprocess.run([helper, "vault", "audit", "dev", kind, dest], cwd=root,
                             env={}, input=stdin, capture_output=True, timeout=10)
        assert (out.returncode == 0) == ok
        for marker in (b"ALIAS_ONE", b"DEMO_", b"Sample Vault", b"OTHER_NAME", dest.encode()):
            assert marker not in out.stdout + out.stderr
        report = json.loads(out.stdout)
        assert report["sourceIdentityVerified"] is report["valuesVerified"] is report["changed"] is False
        assert report["checkedNames"] and report["target"] == kind and report["sourceFields"] == 2
        return report

    for complete in (True, False):
        remote = [{"name": "alias_one"}, {"name": "OTHER_NAME"}]
        if complete:
            remote.append({"name": "DEMO_TWO"})
        data = cli_inventory(github_cli, root, remote, True) if github_cli else json.dumps(remote).encode()
        gh = audit("github", "owner/repository", data, complete)
        assert gh["renamed"] == 1 and gh["additionalNames"] == 1
        assert gh["missingPositions"] == ([] if complete else [2])
        rows = [{"name": "DEMO_ONE", "type": "secret_text"}]
        if complete:
            rows.append({"name": "DEMO_TWO", "type": "secret_text"})
        data = cli_inventory(worker_cli, root, rows) if worker_cli else json.dumps(rows).encode()
        cf = audit("cloudflare", "demo-worker", data, complete)
        assert cf["additionalNames"] == cf["renamed"] == 0
        assert cf["missingPositions"] == ([] if complete else [1])
    assert active.read_bytes() == original


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) not in (2, 3, 4):
        sys.exit("Run python3 -I checks/destination.py /path/to/devkey [/path/to/wrangler [/path/to/gh]]")
    tool = Path(sys.argv[1]).resolve(strict=True)
    cli = Path(sys.argv[2]).resolve(strict=True) if len(sys.argv) >= 3 else None
    gh_cli = Path(sys.argv[3]).resolve(strict=True) if len(sys.argv) == 4 else None
    with TemporaryDirectory() as directory:
        check(tool, cli, gh_cli, Path(directory))
    print("Verified GitHub and Worker name matching, alias counts, missing positions and redaction.")
    if cli:
        print("Verified real Wrangler output against two isolated loopback inventories.")
    if gh_cli:
        print("Verified real GitHub CLI output against two isolated TLS loopback inventories.")
