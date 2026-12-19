"""Compare ShipKey and Rust edits via the same isolated synthetic data set."""
import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
FOLDER = "62b0293a-f456-475f-ac46-0b08b26c801a"
STAGES = ("dev", "test_2", "prod")
SOURCE = """
import {BitwardenBackend} from "./packages/core/src/backends/bitwarden.ts";
const bw = new BitwardenBackend();
for (const ref of JSON.parse(await Bun.stdin.text())) {
    await bw.write({ref,value:"SYNTHETIC_ONLY"});
}
"""
ITEM = "68b73687-5007-4e1f-8291-c872c2857e11"
STUB = """#!/bin/sh
set -eu
case "$1 ${2-}" in
    'status ') echo '{"status":"unlocked"}';;
    'list folders') echo '[{"name":"Demo Vault","id":"FOLDER"}]';;
    'list items')
        test "$3" = --folderid && test "$4" = FOLDER && test "$5" = --search || exit 1
        read -r current < "$HOME/counter"
        cat "$HOME/input-$current"
        echo $((current + 1)) > "$HOME/counter";;
    'edit item') test "$#" = 3 && test "$3" = ITEM || exit 1
        cat >> "$HOME/messages"; echo >> "$HOME/messages";;
    *) exit 2;;
esac
""".replace("FOLDER", FOLDER).replace("ITEM", ITEM)


def compare(bun, checkout, temp):
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", REVISION, "--",
                    "packages", "src", "package.json", "bun.lock"], cwd=checkout, check=True)
    (temp / "cat").symlink_to("/bin/cat")
    stub = temp / "bw"
    stub.write_text(STUB)
    stub.chmod(0o700)
    rows = Path(__file__).with_name("fixtures").joinpath("vault.tsv").read_text().splitlines()
    refs, expected = [], []
    (temp / "counter").write_text("0\n")
    for stage in STAGES:
        for row in rows:
            title, field, _, _ = row.split("\t")
            name = f"example-devkey-{stage}.{field}"
            for update in (False, True):
                fields = [dict(name="example-devkey-qa.DEMO_KEEP", type=1, value="PRIVATE_KEEP")]
                note = dict(id=ITEM, name=title, object="item", folderId=FOLDER, type=2,
                            secureNote=dict(type=0), favorite=True, reprompt=0, notes="PRIVATE_NOTE",
                            creationDate="2026-12-16T00:00:00Z", revisionDate="2026-12-17T00:00:00Z",
                            organizationId=None, deletedDate=None, archivedDate=None, fields=fields)
                if update:
                    fields.insert(0, dict(name=name, type=1, value="PRIVATE_OLD"))
                (temp / f"input-{len(refs)}").write_text(json.dumps([note]))
                refs.append(dict(project="example-devkey", provider=title, vault="Demo Vault",
                                 field=field, env=stage))
                if update:
                    fields[0]["value"] = "SYNTHETIC_ONLY"
                else:
                    fields.append(dict(name=name, type=1, value="SYNTHETIC_ONLY"))
                expected.append(note)
    subprocess.run([bun, "--no-env-file", "--no-install", "-e", SOURCE], cwd=checkout,
                   env=dict(PATH=str(temp), HOME=str(temp)), input=json.dumps(refs).encode(),
                   timeout=120, check=True)
    lines = (temp / "messages").read_text().splitlines()
    assert len(lines) == len(refs) == 312
    for note, line in zip(expected, lines):
        assert json.loads(base64.b64decode(line, validate=True)) == note
    # Feed the actual first ShipKey edit back to the next read. This
    # models the updated note while keeping the entire test off network.
    more, combined = [], []
    (temp / "counter").write_text("0\n")
    for i, (ref, line) in enumerate(zip(refs[1::2], lines[1::2])):
        note = json.loads(base64.b64decode(line, validate=True))
        (temp / f"input-{i}").write_text(json.dumps([note]))
        more.append(dict(ref, field="DEMO_EXTRA"))
        note["fields"].append(dict(name=f'example-devkey-{ref["env"]}.DEMO_EXTRA',
                                   type=1, value="PRIVATE_ADDED"))
        combined.append(note)
    subprocess.run([bun, "--no-env-file", "--no-install", "-e", SOURCE.replace("SYNTHETIC_ONLY", "PRIVATE_ADDED")],
                   cwd=checkout, env=dict(PATH=str(temp), HOME=str(temp)), input=json.dumps(more).encode(),
                   timeout=120, check=True)
    second = (temp / "messages").read_text().splitlines()[len(lines):]
    assert len(second) == len(combined) == 156
    for note, line in zip(combined, second):
        assert json.loads(base64.b64decode(line, validate=True)) == note
    root = Path(__file__).resolve().parents[1]
    result = subprocess.run(["cargo", "test", "--locked", "--offline",
                             "--manifest-path", "devkey/Cargo.toml", "--bin", "devkey",
                             "--", "bitwarden_edit_matches_shipkey_merge", "bitwarden_batch_matches_shipkey_combined"],
                            cwd=root, capture_output=True, check=True)
    assert b"2 passed; 0 failed" in result.stdout


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 3:
        sys.exit("Run as a regular user: python3 -I checks/shipkey-bw-edit.py BUN SHIPKEY_CHECKOUT")
    with tempfile.TemporaryDirectory() as directory:
        compare(Path(sys.argv[1]).resolve(strict=True), Path(sys.argv[2]).resolve(strict=True),
                Path(directory))
    print("Verified 156 appends and 156 replacements using ShipKey and Rust synthetic personal Secure Notes.")
    print("Verified 156 combined Rust payloads against the final contents of two consecutive ShipKey edits.")
