#!/usr/bin/python3 -I
"""Synthetic bw only. No access to the installed CLI, network or user's home."""
import base64
import json
import os
from pathlib import Path
import sys

home = Path(os.environ["HOME"])
mode = (home / "mode").read_text()
assert os.environ["BW_SESSION"] == "FAKE_SESSION"
assert os.environ["BW_NOINTERACTION"] == "true"
assert os.environ["PATH"] == "/usr/bin:/bin" and Path.cwd() == Path("/")
assert "NODE_OPTIONS" not in os.environ
user = "1194ff34-5ab1-4000-8093-c64fbbd2b359"
folder = "62b0293a-f456-475f-ac46-0b08b26c801a"
item = "68b73687-5007-4e1f-8291-c872c2857e11"
field = "example-devkey-dev.DEMO_TEST"
argv = sys.argv[1:]
log = home / "calls"
previous = log.read_text().splitlines() if log.exists() else []
with log.open("a") as out:
    print(" ".join(argv), file=out)
print("PRIVATE_DIAGNOSTIC", file=sys.stderr)
saved = home / "saved"
get = ["get", "item", item]
changed = saved.exists()
before = "2026-12-18T10:00:00Z"
after = "2026-12-19T10:00:00Z"
keep = dict(type=1, name="example-devkey-prod.DEMO_KEEP", value="PRIVATE_KEEP")
target = dict(type=1, name=field, value="SYNTHETIC_ONLY" if changed else "PRIVATE_OLD")
note = dict(object="item", type=2, id=item, name="Example (Test)", folderId=folder,
            organizationId=None, collectionIds=[], deletedDate=None, archivedDate=None,
            creationDate=before, revisionDate=after if changed and mode != "stale" else before,
            fields=[keep], notes="PRIVATE_NOTE", favorite=True, reprompt=0, secureNote={"type": 0})
if mode != "add" or changed:
    note["fields"].insert(0 if mode != "add" else 1, target)
extra = dict(type=1, name="example-devkey-dev.DEMO_EXTRA", value="PRIVATE_ADDED")
if mode.startswith("batch") and changed:
    note["fields"].append(extra)
    if mode == "batch-partial":
        extra["value"] = "PRIVATE_DIFFERENT"
if argv == ["status"]:
    if mode == "switch" and previous.count("status") >= 3:
        user = item
    reply = dict(status="unlocked", userId=user, lastSync="2026-12-19", serverUrl=None)
elif argv == ["list", "folders"]:
    reply = [dict(id=folder, name="Demo Vault")]
elif argv == ["list", "items", "--folderid", folder]:
    reply = [note]
    if mode == "batch-misplaced":
        reply.append(dict(note, id=user, name="Another", fields=[extra]))
    if mode == "duplicate":
        reply.append(dict(note, id=user))
elif argv == get:
    reply = dict(note, passwordHistory=[dict(password="PRIVATE_HISTORY")])
    if mode == "redacted":
        keep["value"] = None
    if mode == "unknown":
        reply["key"] = "PRIVATE_KEY"
    if mode in ("race", "batch-race") and " ".join(get) in previous:
        keep["value"] = "PRIVATE_DIFFERENT"
    if mode == "version" and " ".join(get) in previous:
        reply["revisionDate"] = after
    if mode == "mismatch" and changed:
        reply["notes"] = "PRIVATE_DIFFERENT"
elif argv == ["edit", "item", item]:
    marker = home / ".local/devkey-bw-edit.pending"
    assert (marker.stat().st_mode & 0o777) == 0o600 and not changed
    record = json.loads(marker.read_text())
    assert record.pop("previous") == before and len(record.pop("binding")) == 64 and not record
    data = json.loads(base64.b64decode(sys.stdin.buffer.read().strip(), validate=True))
    target["value"] = "SYNTHETIC_ONLY"
    if mode == "add":
        note["fields"].append(target)
    if mode.startswith("batch"):
        note["fields"].append(extra)
    assert data == note
    saved.touch()
    if mode in ("lost", "batch-lost"):
        sys.exit(7)
    reply = data
else:
    raise AssertionError("unexpected CLI command")
print(json.dumps(reply))
