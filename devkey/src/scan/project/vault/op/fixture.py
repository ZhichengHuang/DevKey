#!/usr/bin/python3 -I
"""Synthetic 1Password process contract for Rust tests. No real credentials."""
import json
import os
from pathlib import Path
import re
import sys

home = Path(os.environ["HOME"])
assert __debug__ and home.resolve() == Path(sys.argv[0]).parent.resolve() and Path.cwd() == Path("/")
assert os.environ["OP_BIOMETRIC_UNLOCK_ENABLED"] == "true"
assert not any("SYNTHETIC" in s for s in [*sys.argv, *os.environ.values()])
account = "a" * 26
vault = "c" * 26
assert sys.argv[1:5] == ["--account", account, "--cache=false", "--format=json"]
args = sys.argv[5:]
tag = home / "tag"
if args == ["whoami"]:
    step = "U"
    result = dict(account_uuid=account, user_uuid="b"*26, url="example.invalid", user_type="HUMAN")
elif args == ["vault", "list"]:
    step = "V"
    result = [dict(id=vault, name="Demo Vault")]
elif (home / "listing").exists() and args in (["item", "list", "--include-archive", "--vault", vault],
                                                ["item", "list", "--vault", vault]):
    step = "L" if "--include-archive" in args else "A"
    result = [dict(id="d"*26, title="Test Provider", vault=dict(id=vault),
                   category="API_CREDENTIAL", additional_information="SYNTHETIC_123")]
    if step == "L":
        result.append(dict(id="e"*26, title="SYNTHETIC_PRIVATE", vault=dict(id=vault), category="LOGIN"))
elif args == ["item", "list", "--include-archive", "--vault", vault]:
    step = "L"
    result = [dict(id="d"*26, title="Test Provider", vault=dict(id=vault),
                   category="API_CREDENTIAL", tags=[tag.read_text()])] if tag.exists() else []
elif args == ["item", "create", "--vault", vault, "-"]:
    step = "C"
    assert not tag.exists()
    raw = sys.stdin.buffer.read(4097)
    assert len(raw) <= 4096 and b"NOT_SELECTED" not in raw
    item = json.loads(raw)
    assert item["title"] == "Test Provider" and item["category"] == "API_CREDENTIAL"
    section, = item["sections"]
    field, = item["fields"]
    assert section == field["section"] and section["label"] == "demo-dev"
    for part in (field, section):
        assert re.fullmatch(r"[a-z2-7]{26}", part["id"])
    assert field["label"] == "KEY_NAME" and field["type"] == "CONCEALED"
    assert field["value"] == "SYNTHETIC_123"
    marker, = item["tags"]
    assert re.fullmatch(r"devkey-[0-9a-f-]{36}", marker)
    tag.write_text(marker)
    result = {"test_output_to_discard": "SYNTHETIC_123"}
else:
    raise SystemExit(1)
with (home / "calls").open("a") as out:
    out.write(step)
print("SYNTHETIC_STDERR", file=sys.stderr)
print(json.dumps(result))
