#!/usr/bin/python3 -I
"""Isolated 1Password CLI substitute. Lose the second edit reply after applying."""
import json
import os
from pathlib import Path
import stat
import sys

home = Path(os.environ["HOME"])
assert __debug__ and home.resolve() == Path(sys.argv[0]).parent.resolve()
assert os.environ["OP_BIOMETRIC_UNLOCK_ENABLED"] == "true"
assert not any("SYNTHETIC" in s for s in [*sys.argv, *os.environ.values()])
account, vault = "a"*26, "c"*26
upstream = Path(sys.argv[0]).name == "op"
if upstream:
    args = sys.argv[1:]
    if args == ["vault", "get", "Demo Vault"]:
        args = ["vault", "list"]
    else:
        if args[:2] in (["item", "list"], ["item", "get"]):
            assert args[-2:] == ["--format", "json"]
            args = args[:-2]
        assert args[-2:] == ["--vault", "Demo Vault"]
        args[-1] = vault
else:
    assert Path.cwd() == Path("/")
    assert sys.argv[1:5] == ["--account", account, "--cache=false", "--format=json"]
    args = sys.argv[5:]
ids = ["d"*26, "e"*26]
done = home / "written"
log = done.read_text() if done.exists() else ""
assert log in ("", "d", "de")
records = [dict(id=k, version=7 + int(k[0] in log), title=name, category="API_CREDENTIAL",
                vault=dict(id=vault, name="Demo Vault")) for k, name in zip(ids, ["Test Provider", "Beta"])]


def sample(index, changed):
    group = dict(id="s"*13, label="demo-dev")
    key = ["KEY_NAME", "SECOND"][index]
    value = "SYNTHETIC_" + (key if changed else "OLD")
    fields = [dict(id="f"*13, label=key, type="CONCEALED", section=group, value=value)]
    groups = [group]
    if index == 0:
        other = dict(id="t"*13, label="demo-staging")
        groups.append(other)
        fields.append(dict(id="g"*13, label=key, type="CONCEALED", section=other, value="SYNTHETIC_STAGE"))
    return dict(**records[index], sections=groups, fields=fields)


if args == ["whoami"]:
    result = dict(account_uuid=account, user_uuid="b"*26, url="example.invalid")
elif args == ["vault", "list"]:
    result = [records[0]["vault"]]
elif args in (["item", "list", "--include-archive", "--vault", vault], ["item", "list", "--vault", vault]):
    result = records
else:
    assert args[0] == "item" and args[3:] == ["--vault", vault]
    i = ids.index(args[2])
    if (home / "audit").exists():
        with (home / "audit").open("a") as audit:
            audit.write(args[1] + ids[i][0] + " ")
    if args[1] == "get":
        result = sample(i, i < len(log))
    else:
        assert args[1] == "edit" and i == len(log)
        if not upstream:
            assert (home / ".devkey-op-push.pending").is_file()
        assert stat.S_ISFIFO(os.fstat(0).st_mode)
        assert json.loads(sys.stdin.buffer.read(32769)) == sample(i, True)
        done.write_text(log + ids[i][0])
        if i == 1 and not upstream:
            raise SystemExit("SYNTHETIC_FAILURE")
        result = {"discard": "SYNTHETIC_RESPONSE"}
print(json.dumps(result))
