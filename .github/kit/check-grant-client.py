"""Exercise only offline subcommands, against disposable keys and SQLite."""
import base64
import json
import hashlib
import os
from pathlib import Path
import sqlite3
import stat
import subprocess
import tempfile

binary = Path(os.environ["CARGO_TARGET_DIR"]).resolve() / "debug/devkey-grant"
site = "https://accounts.example.org"
owner = base64.urlsafe_b64encode(b"o"*32).decode().rstrip("=")


def run(*args, data=None, fail=False):
    value = json.dumps(data) if data is not None else ""
    proc = subprocess.run([binary, *args], input=value, capture_output=True,
                          text=True, timeout=10)
    assert (proc.returncode != 0) == fail, args[0]
    if fail:
        assert not proc.stdout and "canary" not in proc.stderr
    else:
        assert not proc.stderr
    return proc.stdout.strip()


with tempfile.TemporaryDirectory() as scratch:
    root = Path(scratch).resolve()
    issuer, client = root / "issuer", root / "mac"
    public = run("issuer-key", issuer)
    secret = (issuer / "issuer.seed").read_text()
    assert len(public) == len(secret) == 43 and secret != public
    run("issuer-key", issuer, fail=True)
    assert (issuer / "issuer.seed").read_text() == secret
    profile = dict(site=site, owner=owner, target=dict(gateway="catalog.example.org",
                   provider="openai", environment="demo", issuer=public))
    run("init", root / "invalid", data=dict(profile, canary=True), fail=True)
    for provider, endpoint in {
        "openai": "https://api.openai.com/v1/models",
        "anthropic": "https://api.anthropic.com/v1/models",
        "xai": "https://api.x.ai/v1/models",
        "deepseek": "https://api.deepseek.com/v1/models",
        "openrouter": "https://openrouter.ai/api/v1/models",
        "gemini": "https://generativelanguage.googleapis.com/v1beta/models",
    }.items():
        value = dict(profile, target=dict(profile["target"], provider=provider))
        report = json.loads(run("inspect", data=value))
        version = "v1beta" if provider == "gemini" else "v1"
        audience = f"https://catalog.example.org/{provider}/{version}/models"
        data = "\0".join(["devkey.cloud.catalog.test.v1", site, audience, "demo", public])
        resource = base64.urlsafe_b64encode(hashlib.sha256(data.encode()).digest()).decode().rstrip("=")
        assert report == dict(site=site, owner=owner, issuer=public, provider=provider,
                              environment="demo", origin="test", audience=audience, method="GET",
                              upstream=endpoint, resource=resource, maxSeconds=60,
                              maxModels=2048 if provider == "openrouter" else 512)
    for bad in [dict(provider="openai/../canary"), dict(provider="Gemini"), dict(canary="test"),
                dict(gateway="accounts.example.org"), dict(gateway="canary.example.org/path")]:
        run("inspect", data=dict(profile, target={**profile["target"], **bad}), fail=True)
    run("inspect", data=dict(profile, canary="private"), fail=True)
    enrollment = json.loads(run("init", client, data=profile))
    assert run("inspect", client) == run("inspect", data=profile)
    run("init", client, data=profile, fail=True)
    assert json.loads(run("public", client)) == enrollment
    key = client / "client.key"
    assert len(key.read_bytes()) == 32
    for path in (issuer, client, key, client / "client.json", issuer / "issuer.seed"):
        assert stat.S_IMODE(path.stat().st_mode) == (0o700 if path.is_dir() else 0o600)
    device = enrollment["device"]
    args = (site, owner, device)
    for sub in ("enroll", "revoke"):
        for bad in (("https://other.example.org", owner, device),
                    (site, device, device), (site, owner, owner)):
            run(sub, *bad, data=enrollment, fail=True)
        run(sub, *args, data=dict(enrollment, public_key="canary"), fail=True)
    sql = run("enroll", *args, data=enrollment)
    revoke = run("revoke", *args, data=enrollment)
    db = sqlite3.connect(":memory:")
    db.execute("PRAGMA foreign_keys=ON")
    for migration in sorted(Path("cloud/migrations").glob("*.sql")):
        db.executescript(migration.read_text())
    assert db.execute(sql).fetchall() == []
    db.execute("INSERT INTO accounts VALUES(?, 'test', 1, 1)", (owner,))
    assert db.execute(sql).fetchall() == []
    db.execute("UPDATE accounts SET disabled=0")
    assert db.execute(sql).fetchall() == [(device,)]
    ticket = base64.urlsafe_b64encode(b"t"*32).decode().rstrip("=")
    gid = "cg-" + ticket
    run("retire", *args, gid+"'", data=enrollment, fail=True)
    retire = run("retire", *args, gid, data=enrollment)
    assert db.execute(retire).fetchall() == []
    for state in ("pending","approved","collected","denied"):
        db.execute("DELETE FROM catalog_grants")
        db.execute("INSERT INTO catalog_grants VALUES(?,?,?,?,unixepoch()-10,unixepoch()+170,?,?,unixepoch()+45)",
                   (owner,device,ticket,"r"*43,state,"s"*43))
        assert db.execute(retire).fetchall() == ([] if state=="denied" else [(gid,)])
        assert db.execute(retire).fetchall() == []
        if state != "denied":
            assert db.execute("SELECT state,approval_session,approved_until FROM catalog_grants").fetchall() == [("denied",None,None)]
    db.execute("UPDATE catalog_grants SET state='pending',ticket=?", (owner,))
    assert db.execute(retire).fetchall() == []  # Newer request on the same device.
    db.execute("UPDATE catalog_grants SET issued=1,expires=181,ticket=?", (ticket,))
    assert db.execute(retire).fetchall() == []
    assert db.execute("SELECT revoked FROM devices").fetchall() == [(0,)]
    assert db.execute(revoke).fetchall() == [(device,)]
    assert db.execute(revoke).fetchall() == []
    try:
        db.execute(sql)
    except sqlite3.IntegrityError:
        pass
    else:
        raise AssertionError("reenrollment of revoked device")
    assert db.execute("SELECT revoked FROM devices").fetchall() == [(1,)]
    db.close()
    for path in (client, key, client / "client.json"):
        mode = stat.S_IMODE(path.stat().st_mode)
        path.chmod(mode | 0o040)
        run("public", client, fail=True)
        run("inspect", client, fail=path != key)
        path.chmod(mode)
    os.link(key, root / "link")
    run("public", client, fail=True)
    (root / "link").unlink()
    key.rename(root / "original")
    assert run("inspect", client) == run("inspect", data=profile)
    print("Verified offline routing inspection for six providers without device key access.")
    key.symlink_to(root / "original")
    run("public", client, fail=True)
print("Verified private grant files, pinned enrollment, disabled account and irreversible device revocation.")
