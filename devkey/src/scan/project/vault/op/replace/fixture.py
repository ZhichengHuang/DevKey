#!/usr/bin/python3 -I
"""Synthetic single-item edit contract. The marker records only a version."""
import json
import os
from pathlib import Path
import sys

home = Path(os.environ["HOME"])
assert __debug__ and home.resolve() == Path(sys.argv[0]).parent.resolve() and Path.cwd() == Path("/")
assert os.environ["OP_BIOMETRIC_UNLOCK_ENABLED"] == "true"
assert not any("SYNTHETIC" in s for s in [*sys.argv, *os.environ.values()])
account, vault, item = "a"*26, "c"*26, "d"*26
assert sys.argv[1:5] == ["--account", account, "--cache=false", "--format=json"]
args = sys.argv[5:]
marker = home / "version"
version = 8 if marker.exists() else 7
metadata = dict(id=item, version=version, title="Test Provider", vault=dict(id=vault, name="Demo Vault"),
                category="API_CREDENTIAL", tags=["test-tag"], favorite=True)
group = dict(id="s"*13, label="demo-dev")
old, new = "SYNTHETIC_OLD_42", "SYNTHETIC_NEW_42"


def template(value):
    return dict(**metadata, updated_at="2026-01-01", sections=[group], fields=[
        dict(id="notesPlain", label="notesPlain", type="STRING", purpose="NOTES"),
        dict(id="f"*13, label="KEY_NAME", type="CONCEALED", section=group, value=value)])


if args == ["whoami"]:
    step = "U"
    result = dict(account_uuid=account, user_uuid="b"*26, url="example.invalid", user_type="HUMAN")
elif args == ["vault", "list"]:
    step = "V"
    result = [metadata["vault"]]
elif args == ["item", "list", "--include-archive", "--vault", vault]:
    step, result = "L", [metadata]
elif args == ["item", "list", "--vault", vault]:
    step, result = "A", [metadata]
elif args == ["item", "get", item, "--vault", vault]:
    step, result = "G", template(old if version == 7 else new)
elif args == ["item", "edit", item, "--vault", vault]:
    step = "E"
    assert version == 7
    raw = sys.stdin.buffer.read(32769)
    assert len(raw) <= 32768 and old.encode() not in raw
    assert json.loads(raw) == template(new)
    marker.write_text("8")
    result = {"test_output_to_discard": new}
else:
    raise SystemExit(1)
with (home / "calls").open("a") as out:
    out.write(step)
print("SYNTHETIC_STDERR", file=sys.stderr)
print(json.dumps(result))
