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
group = mode.startswith("fields")
fields = [dict(type=1, name=field, value="SYNTHETIC_ONLY")]
if group and mode != "fields-one":
    fields.append(dict(type=1, name="example-devkey-dev.DEMO_EXTRA", value="PRIVATE_ADDED"))
if mode == "fields-eight":
    fields.extend(dict(type=1, name=f"example-devkey-dev.MORE_{i}", value="X"*512) for i in range(6))
argv = sys.argv[1:]
log = home / "calls"
previous = log.read_text().splitlines() if log.exists() else []
with log.open("a") as out:
    print(" ".join(argv), file=out)
print("PRIVATE_DIAGNOSTIC", file=sys.stderr)
saved = home / "receipt"
if argv == ["status"]:
    server = "https://other.example" if mode == "other" else None
    if mode == "switch" and previous.count("status") >= 3:
        user = item
    reply = dict(status="unlocked", userId=user, lastSync="2026-12-19", serverUrl=server)
elif argv == ["list", "folders"]:
    reply = [dict(id=folder, name="Demo Vault")]
elif argv[:4] == ["list", "items", "--folderid", folder]:
    flag = " ".join(argv[4:])
    assert flag in ("", "--archived", "--trash", "--trash --archived")
    note = dict(type=2, id=item, name="Example (Test)", folderId=folder,
                fields=fields)
    reply = []
    if saved.exists() and not flag:
        note["notes"] = saved.read_text()
        if mode == "fields-order":
            note["fields"].reverse()
        if mode == "mismatch":
            note["notes"] = "unrelated"
        if mode == "bad-field":
            note["fields"][0]["type"] = 0
        reply = [note]
        if mode == "duplicate":
            reply.append(dict(note, id=user))
    elif mode == "fields-conflict" and flag == "--trash --archived":
        reply = [dict(note, name="Other", fields=[fields[-1]], deletedDate="2026-12-19")]
    elif mode == "exists" and not flag:
        reply = [dict(note, name=note["name"].upper(), fields=[])]
    elif mode == "misplaced" and not flag:
        reply = [dict(note, name="Another")]
    elif mode == "archived" and flag == "--archived":
        reply = [note]
    elif mode == "trash" and flag == "--trash":
        reply = [dict(note, deletedDate="2026-12-19")]
    elif mode == "race" and flag == "--trash --archived" and " ".join(argv) in previous:
        reply = [dict(note, deletedDate="2026-12-19")]
elif group and argv == ["get", "item", item]:
    reply = dict(object="item", type=2, id=item, name="Example (Test)", folderId=folder,
                 creationDate="2026-12-18T10:00:00Z", revisionDate="2026-12-18T10:00:00Z",
                 fields=fields, notes=saved.read_text(), favorite=False, reprompt=0, secureNote={"type": 0})
    if mode == "fields-corrupt":
        fields[-1]["value"] = "PRIVATE_WRONG"
    if mode == "fields-replaced":
        reply["notes"] = "PRIVATE_CHANGED"
elif argv == ["create", "item"]:
    marker = home / ".local/devkey-bw-create.pending"
    assert (marker.stat().st_mode & 0o777) == 0o600 and not saved.exists()
    binding, opaque = marker.read_text().splitlines()
    assert len(binding) == 64 and len(opaque) == 36
    data = json.loads(base64.b64decode(sys.stdin.buffer.read().strip(), validate=True))
    assert data == dict(type=2, name="Example (Test)", folderId=folder, secureNote={"type": 0},
                        fields=fields,
                        notes="devkey-bw-" + opaque)
    saved.write_text(data["notes"])
    if mode in ("lost","fields-lost"):
        sys.exit(7)
    reply = data
else:
    raise AssertionError("unexpected CLI command")
print(json.dumps(reply))
