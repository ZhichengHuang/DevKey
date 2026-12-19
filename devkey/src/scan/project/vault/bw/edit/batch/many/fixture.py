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
argv = sys.argv[1:]
log = home / "calls"
calls = log.read_text().splitlines() if log.exists() else []
with log.open("a") as out:
    print(" ".join(argv), file=out)
print("PRIVATE_DIAGNOSTIC", file=sys.stderr)
before, after = "2026-12-18T10:00:00Z", "2026-12-19T10:00:00Z"
ids = [f"68b73687-5007-4e1f-8291-c872c2857e1{n}" for n in range(1, 4)]


def note(n, editing=False):
    saved = (home / f"done-{n}").exists()
    keep = dict(type=1, name=f"example-devkey-prod.KEY_{n}", value="PRIVATE_KEEP")
    fields = [keep]
    if saved or editing or n != 2:
        value = f"PRIVATE_NEW_{n}" if saved or editing else f"PRIVATE_OLD_{n}"
        fields.append(dict(type=1, name=f"example-devkey-dev.KEY_{n}", value=value))
    if n == 1 and (saved or editing):
        fields.append(dict(type=1, name="example-devkey-dev.EXTRA", value="PRIVATE_MORE"))
    if mode == "conflict" and n == 3:
        fields.pop()
    if mode == "late" and n == 2 and (home / "done-1").exists():
        keep["value"] = "PRIVATE_CHANGED"
    if mode == "race" and n == 3 and "get item " + ids[2] in calls:
        keep["value"] = "PRIVATE_CHANGED"
    return dict(object="item", type=2, id=ids[n-1], name=f"Note {n}", folderId=folder,
                organizationId=None, collectionIds=[], deletedDate=None, archivedDate=None,
                creationDate=before, revisionDate=after if saved else before,
                fields=fields, notes="PRIVATE_NOTE", favorite=True, reprompt=0, secureNote={"type": 0})


if argv == ["status"]:
    if mode == "switch" and (home / "done-1").exists():
        user = ids[0]
    reply = dict(status="unlocked", userId=user, lastSync=before, serverUrl=None)
elif argv == ["list", "folders"]:
    reply = [dict(name="Demo Vault", id=folder)]
elif argv == ["list", "items", "--folderid", folder]:
    reply = [note(n) for n in range(1, 4)]
elif argv[:2] == ["get", "item"] and len(argv) == 3:
    reply = note(ids.index(argv[2]) + 1)
elif argv[:2] == ["edit", "item"] and len(argv) == 3:
    n = ids.index(argv[2]) + 1
    marker = home / ".local/devkey-bw-edit.pending"
    assert (marker.stat().st_mode & 0o777) == 0o600
    assert set(json.loads(marker.read_text())) == {"binding", "previous"}
    destination = home / f"done-{n}"
    assert not destination.exists()
    data = json.loads(base64.b64decode(sys.stdin.buffer.read().strip(), validate=True))
    assert data == note(n, editing=True)
    destination.touch(exist_ok=False)
    if mode == "lost" and n == 2:
        sys.exit(7)
    reply = note(n)
else:
    raise AssertionError("unexpected CLI command")
print(json.dumps(reply))
