"""Exercise SQL emitted by the packaged Rust CLI against a fresh SQLite database."""
import base64
from hashlib import sha256
import json
import os
from pathlib import Path
import sqlite3
from subprocess import run
from tempfile import TemporaryDirectory
import time


def encode(data):
    return base64.urlsafe_b64encode(data).decode().rstrip("=")


def verify(home):
    binary = Path(os.environ["CARGO_TARGET_DIR"]).resolve() / "debug/devkey-pools"
    database = sqlite3.connect(":memory:", isolation_level=None)
    database.executescript(Path("edge/pool-migrations/0001_pool.sql").read_text())

    def openssl(*args):
        return run(["openssl", *args], cwd=home, check=True, capture_output=True, timeout=10).stdout

    def key(name):
        openssl("genpkey", "-algorithm", "Ed25519", "-out", name)
        raw = openssl("pkey", "-in", name, "-pubout", "-outform", "DER")
        assert len(raw) == 44
        return encode(raw[-32:])

    start = time.time_ns() // 1000000 - 5000
    config = dict(host="example.test", environment="demo", provider="openai", origin="test",
                  issuer=key("issuer"), signer=key("signer"), registry="a1"*32, paid=False, minimumAt=start)
    profile = json.dumps(config).encode() + b"\n"

    def cli(*args, data=b""):
        return run([binary, *args], input=profile+data, cwd=home, env={}, check=True,
                   timeout=5, capture_output=True).stdout.decode().strip()

    scope = cli("scope")
    assert len(scope) == 64

    def release(offset, prior):
        members = [dict(id="demo", kind="plan", secret="DEVKEY_OPENAI_TEST_SLOT_1")]
        pools = dict(demo=dict(provider="openai", origin="test", members=members))
        doc = encode(json.dumps(dict(v=1, at=start+offset, pools=pools)).encode())
        (home / "input").write_bytes(("shipkey-pools:v1." + doc).encode())
        signature = openssl("pkeyutl", "-sign", "-rawin", "-inkey", "signer", "-in", "input")
        raw = json.dumps(dict(doc=doc, sig=encode(signature))).encode() + b"\n"
        digest = sha256(raw).hexdigest()
        statement = cli("activate", scope, prior, digest, data=raw)
        assert statement.count(";") == 1 and encode(raw) in statement
        return digest, statement

    def reject(statement):
        try:
            database.execute(statement)
        except sqlite3.IntegrityError:
            return
        raise AssertionError("accepted invalid transition")

    first, initial = release(0, "initial")
    database.execute(initial)
    second, advance = release(2, first)
    database.execute(advance)
    reject(initial)
    reject(release(3, first)[1])
    reject(release(1, second)[1])
    reject(cli("retire", scope, first))
    reject("UPDATE pool_history SET digest=''")
    reject("DELETE FROM pool_history")
    database.execute(cli("retire", scope, second))
    reject(release(4, second)[1])
    reject(cli("retire", scope, second))
    rows = database.execute("SELECT stamp,digest,prior FROM pool_history ORDER BY stamp").fetchall()
    assert rows == [(start, first, "initial"), (start+2, second, first), (start+3, "", second)]
    database.close()
    print("Verified signed registry activation, rotation and irreversible retirement in isolated SQLite.")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Python assertions required")
    with TemporaryDirectory() as folder:
        verify(Path(folder))
