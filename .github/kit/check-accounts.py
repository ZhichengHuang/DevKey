"""Exercise the Rust operator CLI against an isolated SQLite stand-in for Wrangler."""
import hashlib
import json
import os
from pathlib import Path
import pty
import re
import select
import sqlite3
import subprocess
import sys
import tempfile


def intercept():
    """The only executable on the child's PATH. Never connect to a network."""
    if sys.argv[1:] == ["--version"]:
        print("4.173.1")
        return
    cfg = Path("plan/accounts/wrangler.toml").resolve()
    mode = "--remote" if os.getenv("SIMULATE_CONFIRM") else "--local"
    assert sys.argv[1:-1] == ["d1", "execute", "DB", mode, "--config", str(cfg), "--json", "--command"]
    sql = sys.argv[-1]
    with sqlite3.connect("state") as con:
        con.row_factory = sqlite3.Row
        if not sql.startswith("SELECT"):
            with open("writes", "a", encoding="ascii") as audit:
                audit.write("attempt\n")
        batch = os.getenv("BATCH_RACE") if sql.startswith("WITH wanted") else None
        if batch == "late":
            now = con.execute("SELECT unixepoch()").fetchone()[0]
            con.create_function("unixepoch", 0, lambda: now + 121)
        if batch == "window":
            con.execute("UPDATE registration_approvals SET expires=expires+1 WHERE account_id=?", ("A"*43,))
        if batch == "registered":
            con.execute("INSERT INTO accounts VALUES(?,?,unixepoch(),0)", ("A"*43, "race"))
        if batch == "trigger":
            con.execute("CREATE TRIGGER extra AFTER UPDATE ON accounts BEGIN SELECT 1; END")
        if sql.startswith(("UPDATE devices","UPDATE review_access")):
            if os.getenv("DEVICE_RACE") == "billing":
                con.execute("CREATE TRIGGER extra AFTER UPDATE ON review_access BEGIN UPDATE devices SET revoked=1; END")
            if os.getenv("DEVICE_RACE") == "revoke":
                con.execute("UPDATE devices SET revoked=1")
            if os.getenv("DEVICE_RACE") == "late":
                now = con.execute("SELECT unixepoch()").fetchone()[0]
                con.create_function("unixepoch", 0, lambda: now + 121)
            if os.getenv("DEVICE_RACE") == "key":
                con.execute("UPDATE devices SET public_key='private-response-canary'")
            if os.getenv("DEVICE_RACE") == "state":
                con.execute("UPDATE accounts SET disabled=1")
            if os.getenv("DEVICE_RACE") == "trigger":
                con.execute("CREATE TRIGGER extra AFTER UPDATE ON devices BEGIN SELECT 1; END")
        if os.getenv("SWAP_ACCOUNT_KEY") and sql.startswith(("UPDATE accounts", "UPDATE sessions")):
            con.execute("UPDATE accounts SET public_key='private-response-canary' WHERE id=?",
                        (os.environ["LOGIN_OWNER"],))
        if os.getenv("SWAP_TRIGGER") and sql.startswith("UPDATE accounts"):
            con.execute("DROP TRIGGER disable_sessions")
            con.execute("CREATE TRIGGER disable_sessions AFTER UPDATE ON accounts BEGIN SELECT 1; END")
        if os.getenv("SHIFT_START") and sql.startswith("DELETE"):
            con.execute("UPDATE registration_approvals SET approved_at=approved_at-1")
        if os.getenv("CHANGE") and sql.startswith("DELETE"):
            con.execute("UPDATE registration_approvals SET expires=expires+1")
        if sql.startswith("UPDATE sessions"):
            assert sql.endswith("RETURNING revoked AS result")
            if os.getenv("NEW_LOGIN"):
                con.execute("INSERT INTO sessions VALUES(?,?,unixepoch(),unixepoch()+900,0)",
                            ("N"*43, os.environ["LOGIN_OWNER"]))
        if os.getenv("LATE") and sql.startswith(("INSERT", "UPDATE sessions")):
            now = con.execute("SELECT unixepoch()").fetchone()[0]
            con.create_function("unixepoch", 0, lambda: now + 121)
        if os.getenv("INSPECT"):
            assert sql.startswith("SELECT") and ";" not in sql
            if os.getenv("REVIEW"):
                assert "A"*43 not in sql and "B"*42 not in sql
            con.execute("PRAGMA query_only=ON")
            if os.getenv("DRIFT"):
                cfg.write_bytes(cfg.read_bytes().replace(b"28170", b"28171"))
        rows = [dict(r) for r in con.execute(sql)]
        if sql.startswith("UPDATE review_access") and os.getenv("IGNORE_CHANGE"):
            assert len(rows)==1 and rows[0]["enabled"]==0
            con.rollback()
        if os.getenv("POST_ACCOUNT_KEY") and sql.startswith("UPDATE sessions"):
            con.execute("UPDATE accounts SET public_key='private-response-canary' WHERE id=?",
                        (os.environ["LOGIN_OWNER"],))
        if sql.startswith("UPDATE accounts") and os.getenv("STALE_SESSION"):
            con.execute("INSERT INTO sessions VALUES(?,?,1,901,0)", ("Z"*43, os.environ["STALE_SESSION"]))
        if sql.startswith("UPDATE sessions") and os.getenv("POST_LOGIN"):
            con.execute("INSERT INTO sessions VALUES(?,?,unixepoch(),unixepoch()+900,0)",
                        ("P"*43, os.environ["LOGIN_OWNER"]))
    if batch == "lost":
        sys.exit("private-response-canary")
    if batch == "partial":
        rows.pop()
    if os.getenv("LOST") and sql.startswith("UPDATE"):
        sys.exit("private-response-canary")
    print(json.dumps([{"success": True, "results": rows}]))


def check(root, directory):
    # Only synthetic identifiers. No Cloudflare environment or real CLI.
    fake = directory / "wrangler"
    fake.write_text(f"#!{sys.executable}\n" + Path(__file__).read_text())
    fake.chmod(0o700)
    env = {"PATH": str(directory)}
    bins = Path(os.environ["CARGO_TARGET_DIR"]).resolve() / "debug"
    args = ["example.org", "plan", "--accounts", "test", "staging",
            "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2", "28170", "--registration", "approved"]
    subprocess.run([bins / "devkey-site", "prepare", *args], cwd=directory, env=env, check=True)
    # The site hint works offline, with neither Wrangler nor a database.
    def hint(*plan, ok=False):
        result = subprocess.run([bins / "devkey-accounts", "site-link", *plan],
                                cwd=directory, env={"PATH": str(directory / "missing")},
                                capture_output=True, text=True, timeout=5)
        assert (result.returncode == 0) == ok, result
        assert args[5] not in result.stderr and "staging" not in result.stderr
        if ok:
            assert result.stdout == "devkey-pair://accounts/v1/devkey-accounts.example.org\n"
            origin = "https://devkey-accounts.example.org"
            digest = hashlib.sha256(b"devkey.account.site.v1\0" + origin.encode()).hexdigest().upper()
            assert origin in result.stderr and "-".join(digest[i:i+4] for i in (0, 4, 8)) in result.stderr
        else:
            assert not result.stdout and "devkey-pair://" not in result.stderr

    hint(*args, ok=True)
    hint("--qr", *args)
    hint("other.org", *args[1:])
    hint(*args[:-2])
    hint(*args, "--remote")
    config = directory / "plan/accounts/wrangler.toml"
    original = config.read_bytes()
    config.write_bytes(original.replace(b"example.org", b"changed.org"))
    hint(*args)
    config.write_bytes(original)
    assert not (directory / "state").exists()
    db = sqlite3.connect(directory / "state")
    for path in sorted((root / "cloud/migrations").glob("*.sql")):
        db.executescript(path.read_text())
    first, second = "A" * 43, "B" * 42 + "I"

    # Inspect a real SQLite snapshot through the CLI, using a separate
    # branch of the simulated Wrangler transport with query_only enabled.
    def inspect(action, expected, *counts, remote=False, changed=False, roster=None, queue=None):
        flags = [] if roster is None else ["--roster-stdin"]
        if queue:
            flags.append("--" + queue)
        if counts:
            assert len(counts) == 3
            for field, n in zip(["accounts", "disabled", "sessions"], counts):
                flags.extend(["--expect-" + field, str(n)])
        cfg = directory / "plan/accounts/wrangler.toml"
        original = cfg.read_bytes()
        before = list(db.iterdump())
        settings = env | {"INSPECT": "1"}
        if remote:
            settings["SIMULATE_CONFIRM"] = "yes"
        if changed:
            settings["DRIFT"] = "yes"
        try:
            result = subprocess.run([bins / "devkey-accounts", action,
                                     "--remote" if remote else "--local", *flags, *args],
                                    cwd=directory, env=settings, input=roster or "",
                                    capture_output=True, text=True, timeout=10)
            assert all(v not in result.stdout + result.stderr for v in (first, second, "canary", *sensitive))
            if expected is None:
                assert result.returncode != 0 and not result.stdout
            else:
                assert result.returncode == 0 and result.stdout.strip() == expected, result.stderr
            assert before == list(db.iterdump())
        finally:
            if changed:
                cfg.write_bytes(original)

    with db:
        db.execute("CREATE TABLE d1_migrations (id INTEGER PRIMARY KEY, name TEXT NOT NULL)")
        for i, path in enumerate(sorted((root / "cloud/migrations").glob("*.sql")), 1):
            db.execute("INSERT INTO d1_migrations VALUES (?,?)", (i, path.name))
    empty = "check-site verified. accounts=0 disabled=0 sessions=0 unrevoked_sessions=0 approvals=0"
    sensitive = []
    header = "devkey-roster-v1 https://devkey-accounts.example.org "
    inspect("check-site", empty)
    # Optional history must be a complete known set on each queue.
    db.executescript((root / "cloud/review-schema.sql").read_text())
    for queue in ("catalog", "paid"):
        history = root / "cloud/history"
        setup = (history / (queue + ".sql")).read_text()
        drop = (history / ("remove-" + queue + ".sql")).read_text()
        inspect("check-history", None, queue=queue)
        db.executescript(setup)
        inspect("check-site", empty)
        label = f"check-history queue={queue} expired="
        inspect("check-history", label+"0", queue=queue)
        db.executescript(f"""
          INSERT INTO accounts VALUES ('{first}', 'canary', unixepoch()-700000, 0);
          INSERT INTO decision_{queue} VALUES ('{first}',1,unixepoch()-604800,'TICKET000001','DEVICE000001','denied');
          INSERT INTO decision_{queue} VALUES ('{first}',2,unixepoch()-10,'TICKET000002','DEVICE000001','approved');
        """)
        inspect("check-history", label+"1", queue=queue, remote=True)
        inspect("check-history", None, queue=queue, changed=True)
        db.executescript(f"""
          WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<501)
          INSERT INTO accounts SELECT printf('%043d',i),'canary'||i,unixepoch()-700000,0 FROM n;
          INSERT INTO decision_{queue} SELECT id,1,unixepoch()-700000,'TICKET000003','DEVICE000002','denied'
            FROM accounts WHERE id<>'{first}';
        """)
        inspect("check-history", label+"501+", queue=queue)
        db.executescript(f"DELETE FROM decision_{queue}; DELETE FROM accounts;")
        db.executescript(f"CREATE TRIGGER extra AFTER INSERT ON decision_{queue} BEGIN SELECT 1; END;")
        inspect("check-site", None)
        inspect("check-history", None, queue=queue)
        db.executescript(f"DROP TRIGGER extra; DROP TRIGGER clear_decision_{queue};")
        inspect("check-site", None)
        db.executescript(f"CREATE TRIGGER clear_decision_{queue} AFTER UPDATE ON accounts BEGIN SELECT 1; END;")
        inspect("check-site", None)
        db.executescript(drop + setup)
    inspect("check-site", empty)
    for queue in ("catalog", "paid"):
        db.executescript((history / ("remove-" + queue + ".sql")).read_text())
    db.executescript("DROP TABLE review_requests; DROP TABLE review_access;")
    inspect("check-history", None, queue="another")
    inspect("check-history", None)
    print("Verified bounded read-only history backlog checks for catalog and paid queues.")
    print("Verified both optional history schemas and rejected partial or modified triggers.")
    inspect("check-site", empty+" roster=verified", roster=header+"0\n")
    inspect("check-site", None, roster="")
    inspect("check-site", None, roster=header+"1\n")
    inspect("check-site", None, roster=header+"0\n", changed=True)
    inspect("check-site", None, roster=header.replace("example.org", "another.org")+"0\n")
    inspect("check-site", None, changed=True)
    inspect("check-restore", None, 0, 0, 0)  # Approved registration is still configured.

    def run(action, expected, owner=None, mode="--local", **extra):
        if owner is None:
            owner = first
        proc = subprocess.run([bins / "devkey-accounts", action, mode, *args],
                              input=owner+"\n", text=True, capture_output=True,
                              cwd=directory, env=env | extra, timeout=15)
        assert owner not in proc.stdout + proc.stderr and "canary" not in proc.stderr
        assert all(key not in proc.stdout + proc.stderr for key in sensitive)
        if expected is None:
            assert proc.returncode != 0 and not proc.stdout
        else:
            assert proc.returncode == 0 and expected in proc.stdout, (action, proc.stderr)

    run("status", "account=unregistered approval=none active_sessions=0")
    run("approve", None, mode="--remote")
    run("approve", None, owner=first+"\n"+second)
    writes = directory / "writes"
    assert not writes.exists()
    # Use a private pseudo-terminal and the same fake executable to
    # exercise the confirmation branch without a Cloudflare session.
    def interactive(scenario, action="approve", options=(), owner=None, device=None):
        if owner is None:
            owner = first
        prior = writes.read_bytes() if writes.exists() else b""
        master, slave = pty.openpty()
        cfg = directory / "plan/accounts/wrangler.toml"
        original = cfg.read_bytes()
        proc = subprocess.Popen([bins / "devkey-accounts", action, "--remote", *options, *args],
                                cwd=directory, env=env | {"SIMULATE_CONFIRM": "yes"},
                                stdin=slave, stderr=slave, stdout=subprocess.PIPE)
        try:
            def until(expected):
                data = b""
                while expected not in data:
                    assert len(data) < 4096 and select.select([master], [], [], 5)[0]
                    data += os.read(master, 1024)
                return data
            bulk = action in ("approve-list", "cancel-list")
            pasted = "\napprove AAAAAAAA" if scenario == "paste" else ""
            if not bulk:
                until(b"Public account ID > ")
                if device:
                    os.write(master, (owner+"\n").encode())
                    until(b"Public device ID > ")
                os.write(master, ((device or owner)+pasted+"\n").encode())
            prompt = until(b"to continue > ")
            assert owner.encode() in prompt and args[5].encode() in prompt
            if device:
                assert device.encode() in prompt
                if action == "disable-text-access":
                    assert b"disable paid text" in prompt and b"incur charges" in prompt
                else:
                    assert b"across all routes" in prompt
            if bulk:
                assert prompt.index(second.encode()) < prompt.index(first.encode())
                if scenario == "list-drift":
                    roster([first, second])
            if action == "disable":
                assert b"site_key=matched" in prompt and b"Client registrations remain" in prompt
                assert key_a.encode() not in prompt
            if action == "logout-all":
                assert b"Active sessions at preflight: 2." in prompt and b"can sign in again" in prompt
            answer = re.search(rb"Type (" + action.encode() + rb" [0-9a-f]{8}) to continue", prompt).group(1)
            if scenario == "swapped":
                cfg.write_bytes(original.replace(b"28170", b"28171"))
            if not pasted:
                os.write(master, answer+b"\n")
            result, _ = proc.communicate(timeout=10)
            if scenario == "confirmed":
                assert proc.returncode == 0
                if bulk:
                    assert json.loads(result)["verified"] is True
                else:
                    assert action.encode()+b" verified" in result
            else:
                assert proc.returncode != 0 and not result
                assert (writes.read_bytes() if writes.exists() else b"") == prior
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            os.close(master)
            os.close(slave)
            cfg.write_bytes(original)

    interactive("paste")
    interactive("swapped")
    run("approve", None, LATE="1")
    run("status", "approval=none")
    interactive("confirmed")
    run("approve", None)
    assert len(writes.read_text().splitlines()) == 2
    run("cancel", None, CHANGE="1")
    run("status", "approval=pending")
    run("cancel", "approval=none")

    def review(ids, remote=False, incomplete=False):
        data = f"devkey-approvals-v1 https://devkey-accounts.example.org {args[5]} {len(ids)}\n"
        flags = {"INSPECT": "1", "REVIEW": "1"}
        if remote:
            flags["SIMULATE_CONFIRM"] = "yes"
        proc = subprocess.run([bins / "devkey-accounts", "review-approvals",
                               "--remote" if remote else "--local", *args],
                              input=data+"".join(owner+"\n" for owner in ids),
                              text=True, capture_output=True, cwd=directory, env=env | flags, timeout=15)
        assert (proc.returncode != 0) == incomplete, proc.stderr
        assert not any(owner in proc.stdout+proc.stderr for owner in (first, second))
        if incomplete:
            assert "Unlisted registration approvals" in proc.stderr
        return json.loads(proc.stdout)

    def cancel_reviewed(pin, ok=False, **extra):
        proc = subprocess.run([bins / "devkey-accounts", "cancel", "--local", "--reviewed", pin, *args],
                              input=first+"\n", text=True, capture_output=True, cwd=directory,
                              env=env | extra, timeout=15)
        assert first not in proc.stderr+proc.stdout
        if ok:
            assert proc.returncode == 0 and "cancel verified" in proc.stdout
        else:
            assert proc.returncode and not proc.stdout
            if not extra:
                assert "Review no longer matches" in proc.stderr

    with db:
        db.execute("INSERT INTO registration_approvals VALUES (?,unixepoch()-100,unixepoch()+600)", (first,))
        db.execute("INSERT INTO registration_approvals VALUES (?,unixepoch()+500,unixepoch()+900)", (second,))
    before = writes.read_text()
    report = review([second], incomplete=True)
    assert report["unlisted"] == {"pending": 1, "scheduled": 0, "expired": 0}
    assert report["entries"][0]["state"] == "scheduled"
    run("status", "approval=scheduled", second)
    run("approve", None, second)
    pair = [second, first]
    entries = review(pair)["entries"]
    assert [e["state"] for e in entries] == ["scheduled", "pending"]
    cancel_reviewed(entries[0]["reviewSha256"])
    cancel_reviewed(review(pair, remote=True)["entries"][1]["reviewSha256"])
    with db:
        db.execute("UPDATE registration_approvals SET approved_at=approved_at-1 WHERE account_id=?", (first,))
    cancel_reviewed(entries[1]["reviewSha256"])
    assert writes.read_text() == before
    cancel_reviewed(review(pair)["entries"][1]["reviewSha256"], SHIFT_START="1")
    assert writes.read_text() == before+"attempt\n"
    report = review(pair, remote=True)
    assert report["records"] == 2
    interactive("confirmed", "cancel", ("--reviewed", report["entries"][1]["reviewSha256"]))
    assert review(pair)["entries"][1] == {"position": 2, "state": "absent"}
    run("cancel", "approval=none", second)
    run("approve", "approval=pending")
    pin = review([first])["entries"][0]["reviewSha256"]
    cancel_reviewed(pin, ok=True)
    cancel_reviewed(pin)
    assert review([])["records"] == 0
    print("Verified private registration approval review, guarded cancellation and concurrent window changes.")
    path = directory / "list.txt"
    def roster(ids):
        path.write_text(f"devkey-approvals-v1 https://devkey-accounts.example.org {args[5]} {len(ids)}\n"
                        + "".join(owner+"\n" for owner in ids))
        path.chmod(0o600)

    def bulk(action, pin=None, *, ok=True, remote=False, race="", file=path):
        flags = {"SIMULATE_CONFIRM": "yes"} if remote else {}
        if pin is None:
            flags["INSPECT"] = "1"
        if race:
            flags["BATCH_RACE"] = race
        command = [bins / "devkey-accounts", ("plan-" if pin is None else "") + action + "-list",
                   "--remote" if remote else "--local"]
        if pin is not None:
            command.extend(["--reviewed", pin])
        res = subprocess.run([*command, "--list", file, *args], cwd=directory, input="", text=True,
                             capture_output=True, timeout=15, env=env | flags)
        assert (res.returncode == 0) == ok, (action, race, res.stderr)
        assert not any(text in res.stdout+res.stderr for text in [first, second, "private-response-canary"])
        if race:
            assert "Change unconfirmed" in res.stderr
        if res.stdout:
            data = json.loads(res.stdout)
            if pin is None:
                assert data["ready"] == ok and bool(data["review"]) == ok
                assert data["reviewUntil"] == data["checkedAt"]+120
            else:
                assert ok and data["verified"]
            return data
        assert not ok

    before = writes.read_text()
    many = [f"{n:042}A" for n in range(33)]
    for invalid in ([], [first,first], many):
        roster(invalid)
        bulk("approve", ok=False)
    roster(many[:-1])
    assert len(bulk("approve")["entries"]) == 32
    roster(pair)
    link = directory / "link"
    link.symlink_to(path)
    bulk("approve", ok=False, file=link)
    bulk("approve", ok=False, file=path.name)
    path.chmod(0o644)
    bulk("approve", ok=False)
    path.chmod(0o600)
    pin = bulk("approve")["review"]
    bulk("cancel", pin, ok=False)
    roster(pair[::-1])
    bulk("approve", pin, ok=False)
    roster(pair)
    live = bulk("approve", remote=True)["review"]
    bulk("approve", live, ok=False)
    bulk("approve", live, remote=True, ok=False)
    opts = ("--reviewed", live, "--list", path)
    interactive("swapped", "approve-list", opts)
    interactive("list-drift", "approve-list", opts)
    roster(pair)
    assert writes.read_text() == before
    for race in ("late", "trigger", "registered"):
        bulk("approve", pin, ok=False, race=race)
        assert db.execute("SELECT count(*) FROM registration_approvals").fetchone() == (0,)
        if race == "registered":
            assert bulk("approve", ok=False)["entries"][1]["state"] == "enabled"
            with db:
                db.execute("UPDATE accounts SET disabled=1")
            assert bulk("approve", ok=False)["entries"][1]["state"] == "disabled"
            with db:
                db.execute("DELETE FROM accounts")
        if race == "trigger":
            with db:
                db.execute("DROP TRIGGER extra")
    interactive("confirmed", "approve-list", opts)
    assert review(pair)["records"] == 2
    bulk("approve", ok=False)
    pin = bulk("cancel")["review"]
    bulk("cancel", pin, ok=False, race="window")
    assert review(pair)["records"] == 2
    bulk("cancel", pin, ok=False)
    bulk("cancel", bulk("cancel")["review"], ok=False, race="partial")
    assert review([])["records"] == 0
    bulk("approve", bulk("approve")["review"], ok=False, race="lost")
    assert review(pair)["records"] == 2
    bulk("cancel", bulk("cancel")["review"], ok=False, race="registered")
    assert review([second])["records"] == 1
    with db:
        db.execute("DELETE FROM accounts")
    bulk("approve", ok=False)
    bulk("cancel", ok=False)
    run("cancel", "approval=none", second)
    print("Verified atomic list approvals, terminal review, concurrent registration and missing receipts.")

    # Use fixed public P-256 points and independently derive the account IDs.
    import base64
    def account_id(key):
        raw = b"devkey.account.v1\0https://devkey-accounts.example.org\0" + base64.b64decode(key)
        return base64.urlsafe_b64encode(hashlib.sha256(raw).digest()).decode().rstrip("=")

    key_a = "BGsX0fLhLEJH+Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT+NC4v4af5uO5+tKfA+eFivOM1drMV7Oy7ZAaDe/UfU="
    key_b = "BHzyexiNA09+ilI4AwS1GsPAiWnid/IbNaYLSPxHZpl4B3dVENuO0EApPZrGn3Qw27p9reY86YIpngS3nSJ4c9E="
    a, b = account_id(key_a), account_id(key_b)
    first, second = a, b
    env["LOGIN_OWNER"] = a
    sensitive = [a, b, key_a, key_b]

    with db:
        db.execute("INSERT INTO registration_approvals VALUES (?,unixepoch()-100,unixepoch()-1)", (first,))
    run("approve", "approval=pending")
    with db:
        for i, owner in enumerate((first, second)):
            db.execute("INSERT INTO accounts VALUES(?,?,unixepoch(),0)", (owner, (key_a, key_b)[i]))
            db.execute("INSERT INTO sessions VALUES (?,?,unixepoch(),unixepoch()+900,0)", (str(i)*43, owner))
    run("status", "account=enabled approval=none active_sessions=1")
    run("cancel", None)
    for action in ["logout-all", "disable"]:
        # Simulate drift between the operator check and the conditional write.
        run(action, None, SWAP_ACCOUNT_KEY="1")
        assert db.execute("SELECT disabled FROM accounts WHERE id=?", (first,)).fetchone() == (0,)
        assert db.execute("SELECT SUM(revoked) FROM sessions").fetchone() == (0,)
        before = writes.read_bytes()
        run(action, None)  # A mismatched key at preflight must not reach a write.
        assert writes.read_bytes() == before
        with db:
            db.execute("UPDATE accounts SET public_key=? WHERE id=?", (key_a, first))
    interactive("swapped", "disable")
    # Session management is account-scoped. Preserve replay commitments,
    # disabled flags and unrelated users even when the receipt is lost.
    with db:
        db.execute("INSERT INTO sessions VALUES(?,?,unixepoch(),unixepoch()+900,0)", ("X"*43, first))
        db.execute("INSERT INTO sessions VALUES(?,?,1,901,0)", ("E"*43, first))
        db.execute("INSERT INTO sessions VALUES(?,?,unixepoch(),unixepoch()+900,1)", ("R"*43, first))
    before = writes.read_text()
    run("logout-all", None, mode="--remote")
    interactive("swapped", "logout-all")
    interactive("paste", "logout-all")
    assert writes.read_text() == before
    run("logout-all", None, LATE="1")
    run("status", "active_sessions=2")
    run("logout-all", None, NEW_LOGIN="1")
    run("status", "active_sessions=3")
    assert db.execute("SELECT COUNT(*) FROM sessions WHERE revoked=1").fetchone() == (1,)
    with db:
        db.execute("DELETE FROM sessions WHERE session_hash=?", ("N"*43,))
        db.execute("INSERT INTO sessions VALUES(?,?,1,901,0)", ("E"*43, first))
    interactive("confirmed", "logout-all")
    run("status", "account=enabled approval=none active_sessions=0")
    run("status", "active_sessions=1", second)
    assert dict(db.execute("SELECT session_hash,revoked FROM sessions")) == {
        "0"*43:1, "1"*43:0, "X"*43:1, "E"*43:0, "R"*43:1}
    before = writes.read_text()
    run("logout-all", None)
    assert writes.read_text() == before
    with db:
        db.execute("INSERT INTO sessions VALUES(?,?,unixepoch(),unixepoch()+900,0)", ("L"*43, first))
    run("logout-all", None, LOST="1")
    assert writes.read_text() == before + "attempt\n"
    run("status", "account=enabled approval=none active_sessions=0")
    with db:
        db.execute("INSERT INTO sessions VALUES(?,?,unixepoch(),unixepoch()+900,0)", ("T"*43, first))
    run("logout-all", None, POST_LOGIN="1")
    run("status", "active_sessions=1")
    run("logout-all", "logout-all verified. revoked_sessions=1 account=enabled approval=none active_sessions=0")
    run("status", "active_sessions=1", second)
    # Observe identity drift after a successful update. Never deliver a
    # success receipt for this result or repeat the mutation automatically.
    with db:
        db.execute("INSERT INTO sessions VALUES(?,?,unixepoch(),unixepoch()+900,0)", ("H"*43, first))
    before = writes.read_text()
    run("logout-all", None, POST_ACCOUNT_KEY="1")
    assert writes.read_text() == before + "attempt\n"
    assert db.execute("SELECT revoked FROM sessions WHERE session_hash=?", ("H"*43,)).fetchone() == (1,)
    with db:
        db.execute("UPDATE accounts SET public_key=? WHERE id=?", (key_a, first))
    print("Verified isolated account logout, fresh login races, retained commitments and lost receipts.")
    # Start the existing disable/restore fixture with one session per owner.
    with db:
        db.execute("DELETE FROM sessions WHERE owner=?", (first,))
        db.execute("INSERT INTO sessions VALUES(?,?,unixepoch(),unixepoch()+900,0)", ("0"*43, first))
    before = writes.read_text().count("attempt")
    run("disable", None, LOST="1")
    assert writes.read_text().count("attempt") == before+1
    run("status", "account=disabled approval=none active_sessions=0")
    run("approve", None)
    run("disable", None)
    run("status", "account=enabled approval=none active_sessions=1", second)
    # A valid disable receipt plus zero active sessions is insufficient
    # if even one expired session still has revoked=0.
    run("disable", None, second, STALE_SESSION=second)
    assert db.execute("SELECT disabled FROM accounts WHERE id=?", (second,)).fetchone() == (1,)
    with db:
        db.execute("DELETE FROM sessions WHERE session_hash=?", ("Z"*43,))
        db.execute("UPDATE accounts SET disabled=0 WHERE id=?", (second,))
        db.execute("UPDATE sessions SET revoked=0 WHERE owner=?", (second,))
    assert writes.read_text().count("attempt") == before + 2
    before = writes.read_text().count("attempt")
    print("Verified site-bound account writes, changed keys and an expired unrevoked session.")
    # Reuse the two test accounts after the first was disabled. Verify a
    # closed plan and keep stale session commitments during the restore.
    cfg = directory / "plan/accounts/wrangler.toml"
    cfg.write_bytes(cfg.read_bytes().replace(b'REGISTRATION = "approved"', b'REGISTRATION = "closed"'))
    del args[-2:]
    inspect("check-site", "check-site verified. accounts=2 disabled=1 sessions=2 unrevoked_sessions=1 approvals=0")
    inspect("check-restore", None, 2, 1, 2)
    with db:
        db.execute("UPDATE sessions SET issued=1,expires=901 WHERE revoked=0")
    inspect("check-restore", None, 2, 1, 2)  # Expiry alone does not revoke.
    with db:
        db.execute("UPDATE sessions SET revoked=1")
        db.execute("INSERT INTO registration_approvals VALUES (?,1,901)", ("C"*42+"A",))
    inspect("check-restore", None, 2, 1, 2)  # Expired approvals must also be gone.
    with db:
        db.execute("DELETE FROM registration_approvals")
    with db:
        db.execute("INSERT INTO devices SELECT id,?, 'test-key',0 FROM accounts WHERE disabled=0", ("D"*43,))
    inspect("check-restore", None, 2, 1, 2)  # No historical client may be active.
    with db:
        db.execute("UPDATE devices SET revoked=1")
        db.execute("INSERT INTO catalog_grants SELECT owner,device,?,?,1,181,'denied',NULL,NULL FROM devices",
                   ("T"*43, "R"*43))
    inspect("check-restore", None, 2, 1, 2)  # Even terminal tickets must be purged.
    with db:
        db.execute("DELETE FROM catalog_grants")
        db.execute("DELETE FROM devices")
    inspect("check-restore", None, 2, 0, 2)
    inspect("check-restore", None, 2, 1, 3)
    inspect("check-restore", "check-restore verified. accounts=2 disabled=1 sessions=2 unrevoked_sessions=0 approvals=0",
            2, 1, 2, remote=True)
    db.executescript((history / "catalog.sql").read_text())
    inspect("check-restore", None, 2, 1, 2)  # Reject even empty history on a restored site.
    db.executescript((history / "remove-catalog.sql").read_text())
    with db:
        db.execute("CREATE TABLE catalog_invites(invite TEXT PRIMARY KEY)")
    inspect("check-restore", None, 2, 1, 2)
    with db:
        db.execute("DROP TABLE catalog_invites")
        db.execute("CREATE TABLE catalog_windows(owner TEXT)")
    inspect("check-restore", None, 2, 1, 2)
    with db:
        db.execute("DROP TABLE catalog_windows")
        db.execute("CREATE TABLE catalog_team(resource TEXT,owner TEXT,scope TEXT)")
    inspect("check-restore", None, 2, 1, 2)  # Isolate even empty optional team tables.
    with db:
        db.execute("INSERT INTO catalog_team SELECT ?,id,'owner' FROM accounts WHERE disabled=0", ("R"*43,))
    inspect("check-restore", None, 2, 1, 2)  # A wildcard would apply to future devices.
    with db:
        db.execute("DROP TABLE catalog_team")
        db.execute("CREATE TABLE catalog_cosigns(ticket TEXT PRIMARY KEY)")
    inspect("check-restore", None, 2, 1, 2)
    with db:
        db.execute("DROP TABLE catalog_cosigns")
        db.execute("CREATE UNIQUE INDEX devkey_cosign_session ON sessions(session_hash,revoked)")
    inspect("check-restore", None, 2, 1, 2)
    with db:
        db.execute("DROP INDEX devkey_cosign_session")
    inspect("check-restore", "check-restore verified. accounts=2 disabled=1 sessions=2 unrevoked_sessions=0 approvals=0",
            2, 1, 2)
    print("Verified isolated restore refuses retained team access even without any device.")
    original = "\n".join(db.iterdump())
    with db:
        db.execute("DELETE FROM sessions")
        db.execute("DELETE FROM accounts")
        db.executemany("INSERT INTO accounts VALUES (?,?,1,?)", [(a,key_a,0),(b,key_b,1)])
    roster = header+f"2\ndisabled {b}\nenabled {a}\n"
    totals = " verified. accounts=2 disabled=1 sessions=0 unrevoked_sessions=0 approvals=0"
    inspect("check-site", "check-site"+totals+" roster=verified", roster=roster)
    inspect("check-restore", "check-restore"+totals+" roster=verified", 2, 1, 0, remote=True, roster=roster)
    inspect("check-restore", None, 2, 1, 0, roster=roster.replace(a,b))
    inspect("check-restore", None, 2, 1, 1, roster=roster)
    with db:
        db.execute("UPDATE accounts SET disabled=1-disabled")
    inspect("check-restore", "check-restore"+totals, 2, 1, 0)
    inspect("check-restore", None, 2, 1, 0, roster=roster)
    with db:
        db.execute("UPDATE accounts SET disabled=1-disabled")
        db.execute("UPDATE accounts SET public_key='temp' WHERE disabled=0")
        db.execute("UPDATE accounts SET public_key=? WHERE disabled=1", (key_a,))
        db.execute("UPDATE accounts SET public_key=? WHERE disabled=0", (key_b,))
    inspect("check-site", "check-site"+totals)
    inspect("check-site", None, roster=roster)
    inspect("check-restore", None, 2, 1, 0, roster=roster)
    with db:
        db.execute("UPDATE accounts SET public_key='private-response-canary' WHERE disabled=1")
    inspect("check-site", None, roster=roster)
    db.close()
    (directory / "state").unlink()
    db = sqlite3.connect(directory / "state")
    db.executescript(original)
    print("Verified site-bound roster, swapped account status, mismatched keys and private output.")
    snapshot = "\n".join(db.iterdump())
    for corrupt in [
        "UPDATE d1_migrations SET name='unexpected' WHERE id=2",
        "UPDATE sessions SET owner='absent'",
        "INSERT INTO devices VALUES ('absent','canary','synthetic',0)",
        "UPDATE sessions SET revoked=0 WHERE owner=(SELECT id FROM accounts WHERE disabled=1)",
        "CREATE TRIGGER unplanned AFTER INSERT ON accounts BEGIN SELECT 1; END",
        "DROP INDEX sessions_expiry",
        "DROP TABLE catalog_grants",
        "CREATE TRIGGER altered AFTER INSERT ON catalog_grants BEGIN SELECT 1; END",
    ]:
        with db:
            db.execute("PRAGMA foreign_keys=OFF")
            db.execute(corrupt)
            db.commit()
        inspect("check-site", None)
        db.close()
        (directory / "state").unlink()
        db = sqlite3.connect(directory / "state")
        db.executescript(snapshot)
    run("disable", None, second, SWAP_TRIGGER="yes")
    assert db.execute("SELECT disabled FROM accounts WHERE id=?", (second,)).fetchone() == (0,)
    assert writes.read_text().count("attempt") == before+1
    inspect("check-restore", None, 2, 1, 2)
    run("disable", None, second)
    with db:
        db.execute("DROP TRIGGER disable_sessions")
    run("disable", None, second)
    assert writes.read_text().count("attempt") == before+1
    print("Verified read-only site and restore checks, schema drift, stale sessions and retained commitments.")
    db.close()
    print("Verified local registration, stale changes, lost responses and isolated suspension in SQLite.")


    # A separate disposable DB exercises the actual review and mutation SQL.
    (directory / "state").unlink()
    db = sqlite3.connect(directory / "state")
    for path in sorted((root / "cloud/migrations").glob("*.sql")):
        db.executescript(path.read_text())
    origin = "https://devkey-accounts.example.org"
    digest = hashlib.sha256(("devkey.cloud.client.v1\0"+origin+"\0"+key_b).encode()).digest()
    client = base64.urlsafe_b64encode(digest).decode().rstrip("=")
    with db:
        db.execute("INSERT INTO accounts VALUES (?,?,1,0)", (a,key_a))
        db.execute("INSERT INTO devices VALUES (?,?,?,0)", (a,client,key_b))

    def device_command(action, data, remote=False, pin=None, ok=False, **extra):
        flags = ["--reviewed",pin] if pin else []
        ctx = env | extra
        if remote:
            ctx["SIMULATE_CONFIRM"] = "yes"
        if action in ("review-devices","review-text-access"):
            ctx["INSPECT"] = "1"
        proc = subprocess.run([bins / "devkey-accounts",action,"--remote" if remote else "--local",
                               *flags,*args], cwd=directory, env=ctx, input=data, text=True,
                              capture_output=True, timeout=10)
        assert (proc.returncode == 0) == ok
        assert all(k not in proc.stdout+proc.stderr for k in [a,b,key_a,key_b,client,"canary"])
        return proc.stdout

    header = f"devkey-devices-v1 {origin} {args[5]} {a} "
    data = f"{header}1\n{client}\n"
    pair = f"{a}\n{client}\n"
    def entry(remote=False):
        return json.loads(device_command("review-devices",data,remote,ok=True))["entries"][0]
    pin = entry()["reviewSha256"]
    remote_pin = entry(True)["reviewSha256"]
    assert remote_pin != pin
    unknown = json.loads(device_command("review-devices", header+"0\n"))
    assert not unknown["matched"] and unknown["unlisted"]["unrevoked"] == 1
    previous = writes.read_text()
    for bad in [data+client+"\n", data.replace(origin, "https://other.org"),
                data.replace(args[5], "x"), data.replace(client, "bad"), data.replace(" 1\n"," 2\n")]:
        assert not device_command("review-devices", bad)
    for mode, key, value in [(True,remote_pin,pair),(False,remote_pin,pair),(False,pin,pair+"extra\n"),
                             (False,pin,a+"\n"+first+"\n"),(False,None,pair)]:
        assert not device_command("revoke-device",value,mode,key)
    for scenario in ["swapped", "paste"]:
        interactive(scenario,"revoke-device",["--reviewed",remote_pin],a,client)
    assert writes.read_text()==previous

    review_paid = "review-text-access"
    stop_paid = "disable-text-access"
    assert not device_command(review_paid,data)
    db.executescript((root/"cloud/review-schema.sql").read_text())
    def paid(remote=False):
        return json.loads(device_command(review_paid,data,remote,ok=True))["entries"][0]
    assert paid()=={"position":1,"registration":"unrevoked","textAccess":"notGranted"}
    with db:
        db.execute("INSERT INTO review_access VALUES(?,?,1)",(a,client))
    missing=json.loads(device_command(review_paid,header+"0\n"))
    assert not missing["matched"] and missing["unlistedEnabled"]==1
    extra=json.loads(device_command(review_paid,header+f"2\n{client}\n{a}\n"))
    assert extra["entries"][1]["textAccess"] is None and "disableSha256" not in str(extra)
    paid_pin=paid()["disableSha256"]
    live_pin=paid(True)["disableSha256"]
    assert len({pin,remote_pin,paid_pin,live_pin})==4
    for action,key,mode in [(stop_paid,pin,False),("revoke-device",paid_pin,False),
                            (stop_paid,live_pin,False),(stop_paid,live_pin,True)]:
        assert not device_command(action,pair,mode,key)
    for scenario in ["swapped","paste"]:
        interactive(scenario,stop_paid,["--reviewed",live_pin],a,client)
    assert writes.read_text()==previous
    for race in ["key","state","trigger","late","billing","revoke"]:
        assert not device_command(stop_paid,pair,pin=paid_pin,DEVICE_RACE=race)
        assert db.execute("SELECT enabled FROM review_access").fetchone()==(1,)
        if race=="billing":
            assert not device_command(review_paid,data)
            assert db.execute("SELECT revoked FROM devices").fetchone()==(0,)
        if race=="revoke":
            assert paid()["registration"]=="revoked" and paid()["disableSha256"]!=paid_pin
        with db:
            db.execute("DROP TRIGGER IF EXISTS extra")
            db.execute("UPDATE devices SET public_key=?,revoked=0",(key_b,))
            db.execute("UPDATE accounts SET disabled=0")
    # Even an apparently correct receipt cannot substitute for a fresh read.
    assert not device_command(stop_paid,pair,pin=paid_pin,IGNORE_CHANGE="1")
    assert paid()["textAccess"]=="enabled"
    assert not device_command(stop_paid,pair,pin=paid_pin,LOST="1")
    assert paid()=={"position":1,"registration":"unrevoked","textAccess":"disabled"}
    assert not device_command(stop_paid,pair,pin=paid_pin)
    with db:
        db.execute("UPDATE review_access SET enabled=1")
    interactive("confirmed",stop_paid,["--reviewed",live_pin],a,client)
    assert paid(True)["textAccess"]=="disabled" and entry()["reviewSha256"]==pin
    print("Verified text permission inventory, conditional updates, terminal confirmation and lost response.")

    for race in ["key","state","trigger","late"]:
        assert not device_command("revoke-device",pair,pin=pin,DEVICE_RACE=race)
        assert db.execute("SELECT revoked FROM devices").fetchone()==(0,)
        if race=="key":
            assert not device_command("review-devices",data)
        if race=="state":
            assert entry()["reviewSha256"] != pin
        with db:
            db.execute("UPDATE devices SET public_key=?", (key_b,))
            db.execute("UPDATE accounts SET disabled=0")
            db.execute("DROP TRIGGER IF EXISTS extra")
    assert not device_command("revoke-device",pair,pin=pin,LOST="1")
    assert entry()=={"position":1,"state":"revoked"}
    # Restore the isolated fixture only, for the terminal confirmation case.
    with db:
        db.execute("UPDATE devices SET revoked=0")
    interactive("confirmed","revoke-device",["--reviewed",remote_pin],a,client)
    assert entry(True)=={"position":1,"state":"revoked"}
    assert not device_command("revoke-device",pair,pin=pin)
    db.close()
    print("Verified device list isolation, local and remote review separation, lost receipt and conditional revocation.")


if __name__ == "__main__":
    if Path(sys.argv[0]).name == "wrangler":
        intercept()
    else:
        with tempfile.TemporaryDirectory() as work:
            check(Path.cwd(), Path(work).resolve())
