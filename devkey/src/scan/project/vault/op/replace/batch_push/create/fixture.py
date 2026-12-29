#!/usr/bin/python3 -I
"""Shared synthetic receiver for new ShipKey and DevKey API credentials."""
import json
import os
from pathlib import Path
import re
import stat
import sys

home = Path(os.environ["HOME"])
assert __debug__ and home.resolve() == Path(sys.argv[0]).parent.resolve()
assert os.environ["OP_BIOMETRIC_UNLOCK_ENABLED"] == "true"
assert not any("SYNTHETIC" in s for s in [*sys.argv, *os.environ.values()])
account, vault = "a"*26, "c"*26
upstream = Path(sys.argv[0]).name == "op"
mixed = (home / "mixed").exists()
if upstream:
    args = sys.argv[1:]
    if args == ["vault", "get", "Demo Vault"]:
        args = ["vault", "list"]
    elif args == ["item", "list", "--vault", "Demo Vault", "--format", "json"]:
        args = ["item", "list", "--vault", vault]
    elif mixed and args[:2] in (["item", "get"], ["item", "edit"]):
        if args[1] == "get":
            assert args[-2:] == ["--format", "json"]
            args = args[:-2]
        assert args[-2:] == ["--vault", "Demo Vault"]
        args[-1] = vault
    else:
        assert args == ["item", "create", "--vault", "Demo Vault", "-"]
        args[-2] = vault
else:
    assert Path.cwd() == Path("/")
    assert sys.argv[1:5] == ["--account", account, "--cache=false", "--format=json"]
    args = sys.argv[5:]

store = home / "items"
rows = json.loads(store.read_text()) if store.exists() else []
location = dict(id=vault, name="Demo Vault")

def beta(updated):
    group = dict(id="s"*13, label="demo-dev")
    other = dict(id="t"*13, label="demo-staging")
    return dict(title="Beta", category="API_CREDENTIAL", id="e"*26, vault=location, version=7,
                sections=[group, other],
                fields=[dict(id="f"*13, label="SECOND", type="CONCEALED", section=group,
                             value="SYNTHETIC_SECOND" if updated else "SYNTHETIC_OLD"),
                        dict(id="g"*13, label="SECOND", type="CONCEALED", section=other,
                             value="SYNTHETIC_STAGE")])


if mixed and not rows:
    rows = [beta(False)]
if args == ["whoami"]:
    result = dict(account_uuid=account, user_uuid="b"*26, url="example.invalid")
elif args == ["vault", "list"]:
    result = [location]
elif args in (["item", "list", "--include-archive", "--vault", vault], ["item", "list", "--vault", vault]):
    result = [{k: v for k, v in row.items() if k not in ("fields", "sections")} for row in rows]
elif args == ["item", "create", "--vault", vault, "-"]:
    assert len(rows) < 2 and stat.S_ISFIFO(os.fstat(0).st_mode)
    item = json.loads(sys.stdin.buffer.read(32769))
    pos = len(rows) - int(mixed)
    names = [["KEY_NAME", "EXTRA"], ["SECOND"]][pos]
    ids = [item["sections"][0]["id"], *[f["id"] for f in item["fields"]]]
    assert len(set(ids)) == len(names)+1 == len(ids)
    assert all(re.fullmatch("[a-z2-7]{13}", k) for k in ids)
    section = dict(id=ids[0], label="demo-dev")
    expected = dict(title=["Test Provider", "Beta"][pos], category="API_CREDENTIAL", sections=[section],
                    fields=[dict(id=k, label=label, section=section, type="CONCEALED", value="SYNTHETIC_"+label)
                            for k, label in zip(ids[1:], names)])
    if not upstream:
        tag = json.loads((home / ".devkey-op-push.pending").read_text())["previous"]
        assert re.fullmatch("devkey-[a-z2-7]{26}", tag)
        expected["tags"] = [tag]
    assert item == expected
    rows.append(dict(**item, id=["d"*26, "e"*26][pos], vault=location, version=1))
    store.write_text(json.dumps(rows))
    if mixed:
        with (home / "order").open("a") as audit:
            audit.write("c")
    if not upstream and pos == 1:
        raise SystemExit("SYNTHETIC_LOST")
    result = dict(discard="SYNTHETIC_RESPONSE")
elif mixed and args == ["item", "edit", "e"*26, "--vault", vault]:
    assert rows[0] == beta(False) and stat.S_ISFIFO(os.fstat(0).st_mode)
    assert json.loads(sys.stdin.buffer.read(32769)) == beta(True)
    if not upstream:
        assert json.loads((home / ".devkey-op-push.pending").read_text())["previous"] == "7"
    rows[0] = dict(beta(True), version=8)
    store.write_text(json.dumps(rows))
    with (home / "order").open("a") as audit:
        audit.write("e")
    result = dict(discard="SYNTHETIC_RESPONSE")
else:
    assert (not upstream or mixed) and args[:2] == ["item", "get"] and args[3:] == ["--vault", vault]
    result, = [r for r in rows if r["id"] == args[2]]
    with (home / "reads").open("a") as out:
        out.write(args[2][0])
print(json.dumps(result))
