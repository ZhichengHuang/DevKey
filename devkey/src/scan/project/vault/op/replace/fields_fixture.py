#!/usr/bin/python3 -I
"""Dedicated synthetic receiver shared with ShipKey's mergeConcealedFields."""
import json
import os
from pathlib import Path
import re
import sys

home = Path(os.environ["HOME"])
assert __debug__ and home.resolve() == Path(sys.argv[0]).parent.resolve() and Path.cwd() == Path("/")
assert os.environ["OP_BIOMETRIC_UNLOCK_ENABLED"] == "true"
assert not any("SYNTHETIC" in s for s in [*sys.argv, *os.environ.values()])
account, vault, item = "a"*26, "c"*26, "d"*26
assert sys.argv[1:5] == ["--account", account, "--cache=false", "--format=json"]
args = sys.argv[5:]
mode = (home / "scenario").read_text()
assert mode in ("batch", "batch-lost", "add", "section", "update", "drift", "changed", "corrupt", "lost")
marker = home / "generated"
version = 8 if marker.exists() else 7
metadata = dict(id=item, version=version, title="Test Provider", vault=dict(id=vault, name="Demo Vault"),
                category="API_CREDENTIAL", tags=["synthetic", "second-tag"], favorite=True)
dev = dict(id="s"*13, label="demo-dev")
stage = dict(id="t"*13, label="demo-staging")
old, new = "SYNTHETIC_OLD_42", "SYNTHETIC_NEW_42"
calls = home / "calls"


def field(identity, label, group, value):
    return dict(id=identity, label=label, type="CONCEALED", section=group, value=value)


def sample(generated):
    changed = generated is not None
    other = field("g"*13, "KEY_NAME", stage, "SYNTHETIC_STAGE")
    other["reference"] = "op://Demo Vault/Test Provider/demo-staging/KEY_NAME"
    groups = [stage]
    fields = [dict(id="notesPlain", label="notesPlain", type="STRING", purpose="NOTES"), other]
    if mode != "section":
        groups.append(dev)
        fields.append(field("h"*13, "PEER", dev, "SYNTHETIC_PEER"))
    if mode in ("section", "add"):
        if changed:
            target = dev
            if mode == "section":
                target = dict(id=generated[1], label="demo-dev")
                groups.append(target)
            fields.append(field(generated[0], "KEY_NAME", target, new))
    else:
        fields.append(field("f"*13, "KEY_NAME", dev, new if changed else old))
    if changed and mode.startswith("batch"):
        fields.append(field(generated[0], "EXTRA", dev, "SYNTHETIC_EXTRA"))
    return dict(**metadata, created_at="2026-01-01", updated_at="2026-01-02", sections=groups, fields=fields)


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
    step, result = "G", sample(json.loads(marker.read_text()) if marker.exists() else None)
    if (mode == "drift" and calls.exists() and "G" in calls.read_text()) or (mode == "changed" and version == 8):
        result["fields"][1]["value"] = "SYNTHETIC_DRIFT"
    if mode == "corrupt" and version == 8:
        result["fields"][2]["id"] = "j"*13
elif args == ["item", "edit", item, "--vault", vault]:
    step = "E"
    assert version == 7
    raw = sys.stdin.buffer.read(32769)
    assert len(raw) <= 32768 and old.encode() not in raw
    template = json.loads(raw)
    generated = []
    if mode in ("add", "section", "batch", "batch-lost"):
        generated.append(template["fields"][-1]["id"])
        if mode == "section":
            generated.append(template["sections"][-1]["id"])
        assert len(set(generated)) == len(generated)
        assert all(re.fullmatch("[a-z2-7]{13}", k) for k in generated)
        assert not set(generated).intersection({"s"*13, "t"*13, "g"*13, "h"*13})
    assert template == sample(generated)
    marker.write_text(json.dumps(generated))
    result = {"test_output_to_discard": new}
else:
    raise SystemExit(1)
with calls.open("a") as out:
    out.write(step)
if step == "E" and mode in ("lost", "batch-lost"):
    raise SystemExit(1)
print("SYNTHETIC_STDERR", file=sys.stderr)
print(json.dumps(result))
