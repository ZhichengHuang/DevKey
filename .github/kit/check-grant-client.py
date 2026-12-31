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
import tomllib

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


def test_team_departure(team, target):
    # Full supported roster. Keep one other owner on the deployment.
    # Do not reuse a statement compiled against the clock before its test override.
    sql = sqlite3.connect(":memory:", isolation_level=None, cached_statements=0)
    sql.execute("PRAGMA foreign_keys=ON")
    for migration in sorted(Path("cloud/migrations").glob("*.sql")):
        sql.executescript(migration.read_text())
    sql.executescript(run("team-schema"))
    def label(i):
        return base64.urlsafe_b64encode(i.to_bytes(32, "big")).decode().rstrip("=")
    peer = label(200)
    devices = [label(i) for i in range(1,128)]
    sql.executemany("INSERT INTO accounts VALUES(?,?,1,0)", [(owner,"one"),(peer,"two")])
    sql.executemany("INSERT INTO devices VALUES(?,?,?,0)", [(owner,d,d) for d in devices])
    sql.executemany("INSERT INTO catalog_team VALUES(?,?,?)",
                    [(team,owner,d) for d in devices] + [(team,peer,"owner")])
    sql.executemany("INSERT INTO catalog_grants VALUES(?,?,?,?,unixepoch(),unixepoch()+180,'pending',NULL,NULL)",
                    [(owner,d,label(i+301),team) for i,d in enumerate(devices[:2])])
    entries = [dict(account=owner,role="member",device=d) for d in devices] + [dict(account=peer,role="owner")]
    roster = dict(version=1,site=site,target=target,assignments=entries)
    pin = hashlib.sha256(json.dumps(roster).encode()).hexdigest()
    args = (team,pin,owner,"single")
    for op in ["team-impact","team-offboard"]:
        for invalid in [(team,pin,label(199),"single"),(owner,pin,owner,"single"),
                        (team,"0"*64,owner,"single"),(team,pin,owner,"canary"),
                        (team,pin,"' OR 1--","single"),args + ("extra",)]:
            run(op,*invalid,data=roster,fail=True)
        run(op,*args,data=dict(roster,assignments=entries[:-1]),fail=True)
    impact = run("team-impact",*args,data=roster)
    delete = run("team-offboard",*args,data=roster)
    assert len(delete)<100000 and len(impact)<100000
    def blocked():
        assert sql.execute(impact).fetchall()==[]
        assert sql.execute(delete).fetchall()==[]
        assert sql.execute("SELECT count(*) FROM catalog_team WHERE owner=?",(owner,)).fetchone()==(127,)
    sql.execute("PRAGMA foreign_keys=OFF")
    blocked()
    sql.execute("PRAGMA foreign_keys=ON")
    sql.execute("DELETE FROM catalog_team WHERE owner=?",(peer,))
    blocked()
    sql.execute("INSERT INTO catalog_team VALUES(?,?,'owner')",(team,peer))
    result = sql.execute(impact)
    row = dict(zip([c[0] for c in result.description],result.fetchone(),strict=True))
    assert row["own_pending"]==2 and row["removing"]==127 and row["other_owners"]==1
    clock = row["observed"]
    sql.create_function("unixepoch",0,lambda:clock+130)
    assert sql.execute(delete).fetchall()==[]
    sql.create_function("unixepoch",0,lambda:clock-30)
    assert sql.execute(delete).fetchall()==[]
    sql.create_function("unixepoch",0,lambda:clock)
    # Force a constraint failure on the SECOND grant invalidation. No partial changes.
    sql.execute("CREATE UNIQUE INDEX simulated_conflict ON catalog_grants(owner) WHERE state='denied'")
    try:
        sql.execute(delete).fetchall()
    except sqlite3.IntegrityError:
        pass
    else:
        raise AssertionError("partial departure")
    assert sql.execute("SELECT count(*) FROM catalog_team").fetchone()==(128,)
    assert sql.execute("SELECT count(*) FROM catalog_grants WHERE state='pending'").fetchone()==(2,)
    sql.execute("DROP INDEX simulated_conflict")
    sql.executescript(run("team-cosign-schema"))
    blocked()  # A single-approval removal cannot be applied after a mode change.
    dual = run("team-offboard",team,pin,owner,"dual",data=roster)
    cursor=sql.execute(dual)
    rows=cursor.fetchall()
    assert sorted(rows)==sorted((team,owner,d,pin,127,"dual",clock) for d in devices)
    receipts=[dict(zip([c[0] for c in cursor.description],r,strict=True)) for r in rows]
    with tempfile.TemporaryDirectory() as work:
        path=Path(work)/"removal.json"
        spec=("team-verify-offboard",team,pin,owner,"dual")
        def verify(result, ok=False):
            path.write_text(json.dumps(result))
            path.chmod(0o600)
            out=run(*spec,path,data=roster,fail=not ok)
            if ok:
                assert out=="Matched team removal receipt. assignments=127. Audit the remaining roster."
        valid=[dict(success=True,results=receipts[::-1],meta={})]
        verify(valid,True)
        run(*spec[:-1],"single",path,data=roster,fail=True)
        run(*spec,path,data=dict(roster,assignments=entries[:-1]),fail=True)
        link=Path(work)/"link"
        link.symlink_to(path)
        run(*spec,link,data=roster,fail=True)
        path.chmod(0o644)
        run(*spec,path,data=roster,fail=True)
        verify(valid+valid)
        verify([dict(success=False,results=receipts)])
        for invalid in [[],receipts[1:],receipts+[receipts[0]],receipts[1:]+[receipts[1]],
                        [dict(row,observed=clock-200) for row in receipts]]:
            verify([dict(success=True,results=invalid)])
        for key,value in dict(resource=peer,scope=peer,owner=peer,policy="single",roster_sha256="0"*64,
                              expected_rows=126,observed=clock+1,extra="canary").items():
            verify([dict(success=True,results=[{**receipts[0],key:value}]+receipts[1:])])
    assert sql.execute(dual).fetchall()==[]
    assert sql.execute("SELECT * FROM catalog_team").fetchall()==[(team,peer,"owner")]
    assert sql.execute("SELECT COUNT(*) FROM catalog_grants WHERE state='denied'").fetchone()==(2,)
    assert sql.execute("SELECT COUNT(*) FROM devices WHERE revoked=0").fetchone()==(127,)
    sql.close()
    print("Verified bounded team departure, exact roster, stale plans, schema modes and rollback.")


def config(role):
    path = Path(f"deploy/grant/wrangler.review-{role}.example.toml")
    conf = tomllib.loads(path.read_text())
    assert conf["workers_dev"] is conf["preview_urls"] is False
    assert not {"routes","route"}.intersection(conf)
    assert conf["triggers"] == {"crons":["* * * * *"]}
    assert conf["vars"]["REVIEW_CLEANUP"] == "expired-only"
    assert "REVIEW_STORE_KEY" not in conf["vars"]
    assert conf["main"] == "build/index.js"
    assert not any(k.endswith(("_SEED","_API_KEY")) for k in conf["vars"])
    assert len(conf["d1_databases"]) == 1
    assert conf["d1_databases"][0]["database_id"].startswith("REPLACE_WITH_")
    return conf


account, gateway = config("account"), config("gateway")
assert account["services"] == [{"binding":"REVIEW_GATEWAY_SERVICE","service":gateway["name"]}]
assert account["name"] != gateway["name"]
assert "REVIEW_CLIENT_MANAGERS" not in account["vars"]
assert account["d1_databases"][0]["binding"] == "DB"
assert gateway["d1_databases"][0]["binding"] == "REVIEW_SPENT"
assert "kv_namespaces" not in gateway
assert gateway["vars"]["REVIEW_REVOCATION"] == "d1-live"
assert "REVIEW_REVOCATION" not in account["vars"]
assert {r["name"] for r in account["ratelimits"]} == {"REVIEW_LIMIT","AUTH_LIMIT"}
assert {r["name"] for r in gateway["ratelimits"]} == {"INGRESS_LIMIT","CHAT_LIMIT"}
assert len({r["namespace_id"] for c in (account, gateway) for r in c["ratelimits"]}) == 4
a, g = account["vars"], gateway["vars"]
assert a["REVIEW_STATE"] == g["CATALOG_STATE"] == "disabled"
assert a["REGISTRATION"] == "closed"
assert a["REVIEW_GATEWAY"] == g["GATEWAY_HOST"]
assert a["REVIEW_MODEL"] == g["CHAT_MODEL"]
assert a["REVIEW_ENVIRONMENT"] == g["ENVIRONMENT"]
assert a["REVIEW_PUBLIC_KEY"] == g["REVIEW_ISSUER_ED25519"]
assert a["REVIEW_PUBLIC_KEY"].startswith("REPLACE_WITH_")
print("Verified default-off private gateway and separate account bindings.")


# The budget is an optional overlay on a dedicated paid site. An absent
# or changed trigger must never yield a plausible clean balance.
for invalid in [("0","2","3"), ("1","02","3"), ("2","1","3"), ("1","3","2"),
                ("1","2","3;"), ("1","2","100000001"), ("1","2")]:
    run("budget-schema", *invalid, fail=True)
budget = sqlite3.connect(":memory:")
budget.executescript(Path("cloud/review-schema.sql").read_text())
budget.executescript(run("budget-schema", "100", "150", "300"))
status = run("budget-status")
assert status.startswith("SELECT ") and status.count(";") == 1


def balance():
    rows = budget.execute(status).fetchall()
    assert len(rows) == 1 and rows[0][0] > 0
    assert rows[0][1:] == (100,150,300,0,0,300)


balance()
for op in ["UPDATE review_budget SET used_cents=1,uses=1",
           "DELETE FROM review_budget", "UPDATE review_budget SET max_cents=99"]:
    try:
        budget.execute(op)
    except sqlite3.IntegrityError:
        pass
    else:
        raise AssertionError("unexpected budget mutation")
    balance()
assert not budget.execute(run("finance-status")).fetchall()
budget.executescript(run("finance-schema"))
finance_status = run("finance-status")
assert not budget.execute(status).fetchall()
assert budget.execute(finance_status).fetchone()[1:] == (100,150,300,0,0,300)
budget.execute("DROP TRIGGER review_finance_required")
assert not budget.execute(finance_status).fetchall()
assert not budget.execute(status).fetchall()
budget.execute("DROP TRIGGER review_budget_required")
assert not budget.execute(status).fetchall()
budget.close()
print("Verified optional daily declaration limits, rollback, status and trigger checks.")


def cleanup(role, database, success, recovery=False):
    sql = run("cleanup-query", role)
    assert sql.startswith("SELECT ") and sql.count(";") == 1
    result = database.execute(sql)
    values = dict(zip([c[0] for c in result.description], result.fetchone(), strict=True))
    assert result.fetchone() is None
    assert set(values) == {"role","total","expired","overdue","malformed","enabled","indexed_ok"}
    args = ["check-cleanup", role]
    if recovery:
        args.append("--restored")
    run(*args, data=[{"success": True, "results": [values]}], fail=not success)


# Rehearse the two upgrade snippets against pre-index local tables. A
# future ticket must survive this patch, and a revoked device stays revoked.
upgrade = Path("deploy/grant/REVIEWED.md").read_text().split("```sql\n")
assert len(upgrade) == 3
account_patch, gateway_patch = (block.split("```", 1)[0] for block in upgrade[1:])
for role, schema, patch in [
    ("account", "cloud/review-schema.sql", account_patch),
    ("gateway", "edge/review-spent.sql", gateway_patch),
]:
    db = sqlite3.connect(":memory:")
    db.execute("PRAGMA foreign_keys=ON")
    if role == "account":
        for migration in sorted(Path("cloud/migrations").glob("*.sql")):
            db.executescript(migration.read_text())
        db.execute("INSERT INTO accounts VALUES(?, 'test', 1, 0)", (owner,))
    db.executescript(Path(schema).read_text().split("CREATE INDEX", 1)[0])
    cleanup(role, db, False)
    for index, expires in enumerate([-121, 120]):
        ticket = str(index) * 43
        if role == "account":
            db.execute("INSERT INTO devices VALUES(?,?,?,1)", (owner, ticket, ticket))
            db.execute("INSERT INTO review_access VALUES(?,?,0)", (owner, ticket))
            db.execute("INSERT INTO review_requests VALUES(?,?,?,?,unixepoch()+?-180,unixepoch()+?,'pending','canary',NULL,NULL)",
                       (owner,ticket,ticket,"r"*43,expires,expires))
        else:
            db.execute("INSERT INTO review_spent VALUES(?,unixepoch()+?)", (ticket, expires))
    db.executescript(patch)
    db.executescript(patch)
    cleanup(role, db, role == "gateway")
    cleanup(role, db, False, recovery=True)
    table = "review_requests" if role == "account" else "review_spent"
    assert db.execute("SELECT ticket FROM "+table).fetchall() == [("1"*43,)]
    if role == "account":
        assert db.execute("SELECT sum(revoked) FROM devices").fetchone() == (2,)
        db.execute("UPDATE review_requests SET issued=1,expires=181")
    else:
        db.execute("UPDATE review_spent SET expires=181")
    db.executescript(patch)
    cleanup(role, db, True, recovery=True)
    db.close()
print("Verified both documented review upgrades, replay retention and closed recovery.")


with tempfile.TemporaryDirectory() as scratch:
    root = Path(scratch).resolve()
    issuer, client = root / "issuer", root / "mac"
    public = run("issuer-key", issuer)
    secret = (issuer / "issuer.seed").read_text()
    assert len(public) == len(secret) == 43 and secret != public
    run("issuer-key", issuer, fail=True)
    assert (issuer / "issuer.seed").read_text() == secret
    storage = root / "storage"
    output = run("storage-key", storage)
    stored = (storage / "review.key").read_text()
    assert len(stored) == 43 and stored != secret and stored not in output
    assert stat.S_IMODE(storage.stat().st_mode) == 0o700
    assert stat.S_IMODE((storage / "review.key").stat().st_mode) == 0o600
    run("storage-key", storage, fail=True)
    assert (storage / "review.key").read_text() == stored
    print("Verified private review key creation without disclosure or overwrite.")
    profile = dict(site=site, owner=owner, target=dict(gateway="catalog.example.org",
                   provider="openai", environment="demo", issuer=public))
    control = sqlite3.connect(":memory:")
    schema = Path("edge/review-spent.sql").read_text()
    old, new = schema.split("CREATE TABLE review_control (")
    upgrade = run("control-upgrade")
    assert upgrade == "SELECT ticket,expires FROM review_spent WHERE 0;\nCREATE TABLE review_control (" + new.rstrip()
    control.executescript(old)
    control.execute("INSERT INTO review_spent VALUES(?,unixepoch()+60)", (public,))
    control.executescript(upgrade)
    assert control.execute("SELECT ticket FROM review_spent").fetchall() == [(public,)]
    print("Verified live control migration preserves the existing replay ledger.")
    def gateway_control(*args, model="example-text", value=profile):
        sql = run("control-text", model, *args, data=value)
        assert owner not in sql and site not in sql and secret not in sql
        return control.execute(sql).fetchone()
    def check_status(restored, success):
        row = control.execute(run("control-text", "example-text", "status", data=profile))
        data = [dict(success=True, results=[dict(zip([f[0] for f in row.description], r)) for r in row])]
        run("check-control", *(["--restored"] if restored else []), data=data, fail=not success)
    assert gateway_control("status") is None
    check_status(False, False)
    initial = gateway_control("init")
    assert initial[1:4] == (0, 0, 0)
    check_status(True, True)
    for op in ("status", "pause", "resume", "block"):
        args = {"resume": [initial[0]], "block": [public]}.get(op, [])
        assert gateway_control(op, *args, model="unrelated") is None
        for change in (dict(environment="other"), dict(gateway="other.example.org"), dict(provider="xai")):
            other = dict(profile, target={**profile["target"], **change})
            assert gateway_control(op, *args, value=other) is None
    for args in [("canary'", "init"), ("example-text","block", "canary'"),
                 ("example-text", "resume", "a"*31+"'"), ("example-text", "reset")]:
        run("control-text", *args, data=profile, fail=True)
    run("control-text","example-text","init",data=dict(profile,target=dict(profile["target"],environment="canary'")),fail=True)
    assert gateway_control("resume", initial[0])[1] == 1
    assert gateway_control("resume", initial[0]) is None
    paused = gateway_control("pause")
    assert paused[1] == 0 and paused[3] == paused[4]+180
    check_status(False, True)
    check_status(True, False)
    assert gateway_control("resume", paused[0]) is None
    control.execute("UPDATE review_control SET resume_after=unixepoch()-1")
    assert gateway_control("resume", initial[0]) is None
    assert gateway_control("resume", paused[0])[1] == 1
    ticket = base64.urlsafe_b64encode(b"t"*32).decode().rstrip("=")
    assert gateway_control("block", ticket)[0] == ticket
    control.execute("UPDATE review_blocks SET expires=unixepoch()+500")
    assert gateway_control("block", ticket)[1] >= gateway_control("status")[4]+490
    assert gateway_control("status")[-2:] == (1,0)
    check_status(False, True)
    check_status(True, False)
    control.execute("UPDATE review_blocks SET expires=unixepoch()-121")
    check_status(False, False)
    control.execute("UPDATE review_blocks SET expires=unixepoch()+60")
    control.execute("DROP INDEX review_blocks_expiry")
    check_status(False, False)
    control.close()
    print("Verified scoped live gateway controls, stale resume refusal and ticket retention.")
    run("init", root / "invalid", data=dict(profile, canary=True), fail=True)
    for provider, endpoint in {
        "openai": "https://api.openai.com/v1/models",
        "anthropic": "https://api.anthropic.com/v1/models",
        "xai": "https://api.x.ai/v1/models",
        "deepseek": "https://api.deepseek.com/v1/models",
        "fish": "https://api.fish.audio/model",
        "ark": "https://ark.cn-beijing.volces.com/api/v3/models",
        "elevenlabs": "https://api.elevenlabs.io/v1/models",
        "openrouter": "https://openrouter.ai/api/v1/models",
        "gemini": "https://generativelanguage.googleapis.com/v1beta/models",
    }.items():
        value = dict(profile, target=dict(profile["target"], provider=provider))
        report = json.loads(run("inspect", data=value))
        path = {"gemini": "v1beta/models", "ark": "api/v3/models", "fish": "model"}.get(provider, "v1/models")
        audience = f"https://catalog.example.org/{provider}/{path}"
        no_key = root / provider
        no_key.mkdir(mode=0o700)
        profile_file = no_key / "client.json"
        profile_file.write_text(json.dumps(value))
        profile_file.chmod(0o600)
        assert json.loads(run("gateway", no_key)) == {
            "schema": 1, "gateway": "https://catalog.example.org", "environment": "demo",
            "configuredRoute": {"method": "GET", "url": audience, "provider": provider},
            "health": None, "origin": "test", "token": None, "routes": [], "credentialsReturned": False
        }
        assert list(no_key.iterdir()) == [profile_file]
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
    # Reject a real invite for a different account before attempting HTTP.
    invite = root / "invitation"
    meta = json.loads(run("invite", invite, data=dict(profile, owner=public)))
    assert meta["owner"] == public and meta["activated"] is False
    raw = (invite / "invite.code").read_bytes()
    assert raw.startswith(b"dk1.") and len(raw) == 92
    for payload in (raw, raw + raw, b"canary", b"a"*4097):
        r = subprocess.run([binary, "join", client], input=payload, capture_output=True, timeout=5)
        assert r.returncode and not r.stdout and raw.strip().split(b".")[-1] not in r.stderr
        assert b"canary" not in r.stderr and b"Enrollment not confirmed" not in r.stderr
    run("join", client, "canary", fail=True)
    run("device-status", client, "canary", fail=True)
    assert json.loads(run("public", client)) == enrollment
    print("Verified invite CLI scope mismatch, private input and argument refusals.")
    key = client / "client.key"
    assert len(key.read_bytes()) == 32
    for path in (issuer, client, key, client / "client.json", issuer / "issuer.seed"):
        assert stat.S_IMODE(path.stat().st_mode) == (0o700 if path.is_dir() else 0o600)
    device = enrollment["device"]
    args = (site, owner, device)
    for sub in ("enroll", "revoke", "enable-text", "disable-text"):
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
    db.executescript(run("team-schema"))
    team = json.loads(run("inspect", data=profile))["resource"]
    role = (team, owner, "member", device)
    for op in ["team-add", "team-remove", "team-check"]:
        for bad in [(owner, owner, "owner"), (team, device, "owner"), (team, owner, "owner", device),
                    (team, owner, "member"), (team, owner, "member", "owner"), (team, owner, "member", "' OR 1--")]:
            run(op, *bad, data=profile, fail=True)
    assert db.execute(run("team-add", *role, data=profile)).fetchall() == [(team, owner, device)]
    assert db.execute(run("team-check", *role, data=profile)).fetchone() == (1,)
    assert db.execute(run("team-check", team, owner, "owner", data=profile)).fetchone() == (0,)
    def team_query(entries, fail=False):
        roster = dict(version=1, site=site, target=profile["target"], assignments=entries)
        digest = hashlib.sha256(json.dumps(roster).encode()).hexdigest()
        query = run("team-audit", team, digest, data=roster, fail=fail)
        return digest, query

    member = dict(account=owner, role="member", device=device)
    full = dict(account=owner, role="owner")
    for entries in [[member, full], [full, member], [member, member], [dict(member, role="owner")],
                    [dict(member, device="owner")], [dict(full, extra="canary")],
                    [dict(full, account="canary")], [dict(member, device="' OR 1--")],
                    [dict(member, device=base64.urlsafe_b64encode(bytes([i])*32).decode().rstrip("="))
                     for i in range(129)]]:
        team_query(entries, fail=True)
    expected_pin, audit = team_query([member])
    roster = dict(version=1, site=site, target=profile["target"], assignments=[member])
    run("team-audit", owner, expected_pin, data=roster, fail=True)
    run("team-audit", team, "0"*64, data=roster, fail=True)

    def check_audit(query, pin, success, **fields):
        cursor = db.execute(query)
        result = dict(zip([x[0] for x in cursor.description], cursor.fetchone(), strict=True))
        assert all(result[key] == n for key,n in fields.items())
        data = [dict(success=True, results=[result], meta={})]
        out = run("team-verify", team, pin, data=data, fail=not success)
        if success:
            assert out == "Verified team snapshot. assignments=" + str(result["assignments"])
            run("team-verify", team, "0"*64, data=data, fail=True)
            run("team-verify", owner, pin, data=data, fail=True)
            for invalid in [data * 2, [dict(success=False, results=[result])],
                            [dict(success=True, results=[dict(result, extra="canary")])],
                            [dict(success=True, results=[dict(result, observed=result["observed"]-121)])],
                            [dict(success=True, results=[dict(result, observed=result["observed"]+600)])],
                            [dict(success=True, results=[list(result.values())])]]:
                run("team-verify", team, pin, data=invalid, fail=True)

    check_audit(audit, expected_pin, True, assignments=1)
    db.execute("UPDATE devices SET revoked=1")
    check_audit(audit, expected_pin, False, inactive=1)
    db.execute("UPDATE devices SET revoked=0")
    db.execute("INSERT INTO catalog_grants VALUES(?,?,?, ?,unixepoch(),unixepoch()+180,'pending',NULL,NULL)",
               (owner, device, ticket, team))
    empty_pin, empty = team_query([])
    check_audit(empty, empty_pin, False, unexpected=1, outside_roster=1)
    db.execute("DELETE FROM catalog_grants")
    db.execute("CREATE TRIGGER conflicting AFTER DELETE ON catalog_team BEGIN SELECT 1; END")
    check_audit(audit, expected_pin, False, schema_ok=0)
    assert db.execute(run("team-remove", *role, data=profile)).fetchone() is None
    db.execute("DROP TRIGGER conflicting")
    for invalid in ["UPDATE catalog_team SET scope='owner'", run("team-add", team, owner, "owner", data=profile),
                    run("team-add", team, owner, "member", ticket, data=profile)]:
        try:
            db.execute(invalid)
        except sqlite3.IntegrityError:
            continue
        raise AssertionError("unsafe roster change")
    assert db.execute(run("team-remove", *role, data=profile)).fetchall() == [(team, owner, device)]
    assert db.execute(run("team-check", *role, data=profile)).fetchone() == (0,)
    check_audit(empty, empty_pin, True, assignments=0)
    test_team_departure(team, profile["target"])
    print("Verified pinned team inventory, empty roster, stale devices and inconsistent grants.")
    db.executescript(Path("cloud/review-schema.sql").read_text())
    for model, n in (("org/example", "32"), ("model", "0"), ("model", "65")):
        run("inspect-text", model, n, data=profile, fail=True)
    plan = json.loads(run("inspect-text", "example", "32", data=profile))
    assert plan["maxUses"] == 1 and plan["mayBill"] and plan["maxTokens"] == 32
    declared = {"text": "canary", "details": {"title": "canary", "spend": {"limitUsd": 0.08}}}
    checked = run("check-text-json", "openai", "example", "32", data=declared)
    assert json.loads(checked) == dict(localOnly=True, inputValid=True, submitted=False, spendEnforced=False)
    run("check-text-json", "openai", "example", "32", data=dict(declared, details={}), fail=True)
    run("request-text-json", client, "example", "32", data=dict(declared, details={}), fail=True)
    run("request-text", client, "example", "65", data="canary", fail=True)
    for display in ("--review-link", "--review-qr"):
        # Redirected descriptors must fail before any request or link output.
        rejected = subprocess.run([binary, "request-text", client, "example", "32", display],
                                  capture_output=True, text=True, input="canary", timeout=5)
        assert rejected.returncode == 1 and not rejected.stdout
        assert "private foreground terminal" in rejected.stderr
        assert "canary" not in rejected.stderr and "devkey-pair://" not in rejected.stderr
        run("request-text", client, "example", "32", display, display, data="canary", fail=True)
    enable = run("enable-text", *args, data=enrollment)
    disable = run("disable-text", *args, data=enrollment)
    db.execute("UPDATE accounts SET disabled=1")
    assert db.execute(enable).fetchall() == []
    db.execute("UPDATE accounts SET disabled=0")
    assert db.execute(enable).fetchall() == [(device,)]
    run("retire-text", *args, "cg-"+ticket, data=enrollment, fail=True)
    cancel = run("retire-text", *args, ticket, data=enrollment)
    for state in ("pending", "approved", "spent", "denied"):
        db.execute("DELETE FROM review_requests")
        db.execute("INSERT INTO review_requests VALUES(?,?,?,?,unixepoch()-10,unixepoch()+170,?,?,?,unixepoch()+50)",
                   (owner,device,ticket,"r"*43,state,"canary","s"*43))
        assert db.execute(cancel).fetchall() == ([(ticket,)] if state in ("pending","approved") else [])
        assert db.execute(cancel).fetchall() == []
        if state in ("pending","approved"):
            assert db.execute("SELECT state,details,approval_session,approved_until FROM review_requests").fetchall() == [("denied",None,None,None)]
    assert db.execute(disable).fetchall() == [(device,)]
    assert db.execute(disable).fetchall() == []
    try:
        db.execute(enable)
    except sqlite3.IntegrityError:
        pass
    else:
        raise AssertionError("reactivated paid enrollment")
    assert db.execute("SELECT enabled FROM review_access").fetchall() == [(0,)]
    print("Verified separate paid enrollment, ticket cancellation and one-way disable.")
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
        run("gateway", client, fail=path != key)
        path.chmod(mode)
    os.link(key, root / "link")
    run("public", client, fail=True)
    (root / "link").unlink()
    assert json.loads(run("status",client)) == {"state":"empty","localOnly":True,"canWait":False}
    run("wait",client,"cg-"+owner,fail=True)
    run("status",client,"--canary",fail=True)
    run("request",client,"--canary",fail=True)
    assert not (client/"catalog-request.json").exists()
    key.rename(root / "original")
    run("status",client,fail=True)
    assert run("inspect", client) == run("inspect", data=profile)
    print("Verified offline routing inspection for nine providers without device key access.")
    run("gateway", client)
    run("gateway", "unknown", client, fail=True)
    run("gateway", "check", client, "https://canary.example.org", fail=True)
    run("read", client, "--canary", fail=True)
    print("Verified nine configured routes with no claims of live access or returned credentials.")
    key.symlink_to(root / "original")
    run("public", client, fail=True)
print("Verified private grant files, pinned enrollment, disabled account and irreversible device revocation.")
