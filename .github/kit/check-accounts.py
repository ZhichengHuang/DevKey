"""Exercise the Rust operator CLI against an isolated SQLite stand-in for Wrangler."""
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
        if os.getenv("CHANGE") and sql.startswith("DELETE"):
            con.execute("UPDATE registration_approvals SET expires=expires+1")
        if os.getenv("LATE") and sql.startswith("INSERT"):
            now = con.execute("SELECT unixepoch()").fetchone()[0]
            con.create_function("unixepoch", 0, lambda: now + 121)
        rows = [dict(r) for r in con.execute(sql)]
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
    db = sqlite3.connect(directory / "state")
    for path in sorted((root / "cloud/migrations").glob("*.sql")):
        db.executescript(path.read_text())
    first, second = "A" * 43, "B" * 42 + "I"

    def run(action, expected, owner=first, mode="--local", **extra):
        proc = subprocess.run([bins / "devkey-accounts", action, mode, *args],
                              input=owner+"\n", text=True, capture_output=True,
                              cwd=directory, env=env | extra, timeout=15)
        assert owner not in proc.stdout + proc.stderr and "canary" not in proc.stderr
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
    def interactive(scenario):
        master, slave = pty.openpty()
        cfg = directory / "plan/accounts/wrangler.toml"
        original = cfg.read_bytes()
        proc = subprocess.Popen([bins / "devkey-accounts", "approve", "--remote", *args],
                                cwd=directory, env=env | {"SIMULATE_CONFIRM": "yes"},
                                stdin=slave, stderr=slave, stdout=subprocess.PIPE)
        try:
            def until(expected):
                data = b""
                while expected not in data:
                    assert len(data) < 4096 and select.select([master], [], [], 5)[0]
                    data += os.read(master, 1024)
                return data
            until(b"Public account ID > ")
            pasted = "\napprove AAAAAAAA" if scenario == "paste" else ""
            os.write(master, (first+pasted+"\n").encode())
            prompt = until(b"to continue > ")
            assert first.encode() in prompt and args[5].encode() in prompt
            answer = re.search(rb"Type (approve [0-9a-f]{8}) to continue", prompt).group(1)
            if scenario == "swapped":
                cfg.write_bytes(original.replace(b"28170", b"28171"))
            if not pasted:
                os.write(master, answer+b"\n")
            result, _ = proc.communicate(timeout=10)
            if scenario == "confirmed":
                assert proc.returncode == 0 and b"approve verified" in result
            else:
                assert proc.returncode != 0 and not result and not writes.exists()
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
    with db:
        db.execute("INSERT INTO registration_approvals VALUES (?,unixepoch()-100,unixepoch()-1)", (first,))
    run("approve", "approval=pending")
    with db:
        for i, owner in enumerate((first, second)):
            db.execute("INSERT INTO accounts VALUES(?,?,unixepoch(),0)", (owner, str(i)))
            db.execute("INSERT INTO sessions VALUES (?,?,unixepoch(),unixepoch()+900,0)", (str(i)*43, owner))
    run("status", "account=enabled approval=none active_sessions=1")
    run("cancel", None)
    before = writes.read_text().count("attempt")
    run("disable", None, LOST="1")
    assert writes.read_text().count("attempt") == before+1
    run("status", "account=disabled approval=none active_sessions=0")
    run("approve", None)
    run("disable", None)
    run("status", "account=enabled approval=none active_sessions=1", second)
    with db:
        db.execute("DROP TRIGGER disable_sessions")
    run("disable", None, second)
    assert writes.read_text().count("attempt") == before+1
    db.close()
    print("Verified local registration, stale changes, lost responses and isolated suspension in SQLite.")


if __name__ == "__main__":
    if Path(sys.argv[0]).name == "wrangler":
        intercept()
    else:
        with tempfile.TemporaryDirectory() as work:
            check(Path.cwd(), Path(work).resolve())
