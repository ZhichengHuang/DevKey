"""Exercise a freshly prepared site with Wrangler on loopback and disposable accounts."""
import contextlib
import http.client
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import ssl
import subprocess
import sys
import tempfile
import time

PORT = 8989  # Bound into cloud/examples/local-proof.rs
HOST = "127.0.0.1"
ORIGIN = f"https://{HOST}:{PORT}"


def request(path, status, body=None, secret=None):
    # Only disposable proofs, fixed loopback listener, no proxies or redirects.
    conn = http.client.HTTPSConnection(HOST, PORT, timeout=5, context=ssl._create_unverified_context())
    try:
        headers = {"Content-Type": "application/json"}
        if secret:
            headers["Authorization"] = "Bearer " + secret
        conn.request("GET" if body is None else "POST", "/v1/" + path,
                     None if body is None else json.dumps(body), headers)
        result = conn.getresponse()
        assert result.status == status, (path, status, result.status)
        if body is not None:
            assert result.getheader("Cache-Control") == "no-store"
        data = result.read(8192)
        if status == 200:
            return json.loads(data)
    finally:
        conn.close()


@contextlib.contextmanager
def serving(env, directory, state):
    with socket.socket() as probe:
        probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        probe.bind((HOST, PORT))
    command = ["wrangler", "dev", "--local", "--config", "wrangler.toml", "--persist-to", state,
               "--ip", HOST, "--port", str(PORT), "--local-protocol", "https",
               "--infer-origin-from-routes=false", "--var", "AUDIENCE:" + ORIGIN]
    proc = subprocess.Popen(command, cwd=directory, env=env, start_new_session=True,
                            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(90):
            if proc.poll() is not None:
                raise RuntimeError("Local Wrangler exited at startup")
            try:
                request("register", 404)
                break
            except (OSError, http.client.HTTPException):
                time.sleep(.5)
        else:
            raise RuntimeError("Local Wrangler did not become ready")
        yield
    finally:
        if proc.poll() is None:
            os.killpg(proc.pid, signal.SIGTERM)
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(proc.pid, signal.SIGKILL)
                proc.wait()


def drill(root, tools, pinned, previous):
    env = dict(HOME=str(root), PATH=os.environ["PATH"], WRANGLER_SEND_METRICS="false",
               WRANGLER_HIDE_BANNER="true", CI="true")
    plan = root / "plan"
    args = ["example.org", plan, "--accounts", "devkey-test", "devkey-test-db",
            "5af7c798-bbdc-4a71-9a11-d3c2e1b81bd2", "29101", "--subdomain", "join",
            "--registration", "approved"]
    config = plan / "accounts" / "wrangler.toml"

    def run(*cmd, account=None):
        return subprocess.run(cmd, env=env, cwd=root, check=True, capture_output=True, text=True,
                              input="" if account is None else account["account_id"] + "\n",
                              timeout=90).stdout

    def admin(action, account=None):
        return run(tools / "devkey-accounts", action, "--local", *args, account=account)

    assert "4.173.1" in run("wrangler", "--version")
    review = tools / "devkey-review"
    report = json.loads(run(review, "prepare-accounts", *previous, *args))
    assert report["prepared"] and report["registration"] == "approved"
    dry = run("wrangler", "deploy", "--dry-run", "--config", config)
    assert all(word in dry for word in ("join.example.org", "AUTH_LIMIT", "devkey-test-db", "approved"))
    assert json.loads(run(review, "check-accounts", *previous, *args)) == dict(report, prepared=False)

    def revise(old, new, source, target, mode):
        result = json.loads(run(review, "revise-accounts", *old, *new, target[1],
                                "--next-registration", mode, *source))
        assert result["registration"] == mode and result["previousRegistration"] != mode
        assert not result["cloudChanged"] and not result["deploymentAuthorized"]
        directory = target[1] / "accounts"
        dry = run("wrangler", "deploy", "--dry-run", "--config", directory / "wrangler.toml")
        assert all(word in dry for word in ("join.example.org", "AUTH_LIMIT", "devkey-test-db", mode))
        assert json.loads(run(review, "check-accounts", *new, *target))["registration"] == mode
        return directory

    closed = [args[0], root / "upgrade", *args[2:-2]]
    reopened = [args[0], root / "rollback", *args[2:]]
    upgrade = revise(previous, pinned, args, closed, "closed")
    rollback = revise(pinned, previous, closed, reopened, "approved")
    state = config.parent / ".wrangler/state"
    def migrate(directory):
        run("wrangler", "d1", "migrations", "apply", "DB", "--local", "--config",
            directory / "wrangler.toml", "--persist-to", state)

    migrate(config.parent)
    assert "accounts=0 disabled=0 sessions=0" in admin("check-site")
    print("Verified archived Worker, custom host, approved mode and four local D1 migrations.")

    def proof():
        return json.loads(run(tools / "examples/local-proof", "--sessions"))

    def login(acct, index, status):
        session = acct["sessions"][index]
        request("session", status, session["login"])
        if status == 200:
            assert request("me", 200, {}, session["secret"])["account_id"] == acct["account_id"]

    first = proof()
    admin("approve", first)
    second = proof()
    assert first["account_id"] != second["account_id"]
    with serving(env, config.parent, state):
        login(second, 0, 403)
        login(first, 0, 200)
        login(first, 1, 200)
        login(second, 0, 403)
    assert "accounts=1 disabled=0 sessions=2 unrevoked_sessions=2 approvals=0" in admin("check-site")
    admin("approve", second)
    with serving(env, config.parent, state):
        login(second, 0, 200)
        request("logout-all", 200, {}, first["sessions"][1]["secret"])
        for session in first["sessions"][:2]:
            request("me", 403, {}, session["secret"])
        assert request("me", 200, {}, second["sessions"][0]["secret"])["account_id"] == second["account_id"]
    migrate(upgrade)
    with serving(env, upgrade, state):
        login(second, 1, 200)
        for session in first["sessions"][:2]:
            request("me", 403, {}, session["secret"])
        assert request("me", 200, {}, second["sessions"][0]["secret"])["account_id"] == second["account_id"]
    assert "accounts=2 disabled=0 sessions=4 unrevoked_sessions=2 approvals=0" in admin("check-site")
    print("Verified two local approvals, rejection before approval and independent session revocation.")


    third = proof()
    admin("approve", third)
    with serving(env, upgrade, state):
        login(third, 0, 403)
    with serving(env, rollback, state):
        login(third, 0, 200)
        request("me", 403, {}, first["sessions"][0]["secret"])
        assert request("me", 200, {}, second["sessions"][1]["secret"])["account_id"] == second["account_id"]
    assert "accounts=3 disabled=0 sessions=5 unrevoked_sessions=3 approvals=0" in admin("check-site")
    print("Verified local upgrade and rollback, existing login, session isolation and closed registration.")


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) not in (5, 8) or not shutil.which("wrangler"):
        sys.exit("Usage: python3 -I checks/site-drill.py DEBUG_BIN_DIR REV SHA256 ACCOUNTS_ZIP [OLD_REV OLD_SHA OLD_ZIP] (needs Wrangler)")
    os.umask(0o077)
    def release(offset):
        return [*sys.argv[offset:offset+2], Path(sys.argv[offset+2]).resolve(strict=True)]

    with tempfile.TemporaryDirectory() as folder:
        drill(Path(folder), Path(sys.argv[1]).resolve(strict=True),
              release(2), release(5 if len(sys.argv) == 8 else 2))
