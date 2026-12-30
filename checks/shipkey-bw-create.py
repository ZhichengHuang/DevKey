"""Compare ShipKey and Rust creation via the same isolated synthetic data set."""
import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
FOLDER = "62b0293a-f456-475f-ac46-0b08b26c801a"
ITEM = "68b73687-5007-4e1f-8291-c872c2857e11"
STAGES = ("dev", "test_2", "prod")
SOURCE = """
import {BitwardenBackend} from "./packages/core/src/backends/bitwarden.ts";
const bw = new BitwardenBackend();
for (const ref of JSON.parse(await Bun.stdin.text())) {
    await bw.write({ref,value:"SYNTHETIC_ONLY"});
}
"""
STUB = """#!/bin/sh
set -eu
case "$1 ${2-}" in
    'status ') echo '{"status":"unlocked"}';;
    'list folders') echo '[{"name":"Demo Vault","id":"FOLDER"}]';;
    'list items')
        test "$3" = --folderid && test "$4" = FOLDER && test "$5" = --search || exit 1
        if test -f "$HOME/counter"; then
            read -r n < "$HOME/counter"
            cat "$HOME/item-$n"
            echo $((n + 1)) > "$HOME/counter"
        else
            echo '[]'
        fi;;
    'edit item') test "$#" = 3 && test "$3" = ITEM || exit 1
        cat >> "$HOME/edits"; echo >> "$HOME/edits";;
    'get template') test "$3" = item; echo '{"notes":"Template note","type":1}';;
    'create item') test "$#" = 2; cat >> "$HOME/messages"; echo >> "$HOME/messages";;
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
    refs = []
    for stage in STAGES:
        for row in rows:
            title, field, _, _ = row.split("\t")
            refs.append(dict(project="example-devkey", provider=title, vault="Demo Vault",
                             field=field, env=stage))
    subprocess.run([bun, "--no-env-file", "--no-install", "-e", SOURCE], cwd=checkout,
                   env=dict(PATH=str(temp), HOME=str(temp)), input=json.dumps(refs).encode(),
                   timeout=120, check=True)
    lines = (temp / "messages").read_text().splitlines()
    assert len(lines) == len(refs) == 156
    for i, (ref, line) in enumerate(zip(refs, lines)):
        payload = json.loads(base64.b64decode(line, validate=True))
        (temp / f"item-{i}").write_text(json.dumps([dict(payload, id=ITEM)]))
        assert payload.pop("notes") == "Template note"
        name = f'example-devkey-{ref["env"]}.{ref["field"]}'
        assert payload == dict(folderId=FOLDER, name=ref["provider"], type=2,
                               secureNote=dict(type=0),
                               fields=[dict(type=1, name=name, value="SYNTHETIC_ONLY")])
    # Replay each first write as an existing item and append a second
    # field with the original adapter. Compare the resulting note, not
    # the number of calls: DevKey creates the entire group in one call.
    (temp / "counter").write_text("0\n")
    extra = [dict(ref, field="DEMO_EXTRA") for ref in refs]
    subprocess.run([bun, "--no-env-file", "--no-install", "-e",
                    SOURCE.replace("SYNTHETIC_ONLY", "PRIVATE_ADDED")], cwd=checkout,
                   env=dict(PATH=str(temp), HOME=str(temp)), input=json.dumps(extra).encode(),
                   timeout=120, check=True)
    edits = (temp / "edits").read_text().splitlines()
    assert len(edits) == len(refs)
    for i, (ref, line) in enumerate(zip(refs, edits)):
        payload = json.loads(base64.b64decode(line, validate=True))
        expected, = json.loads((temp / f"item-{i}").read_text())
        expected["fields"].append(dict(type=1, name=f'example-devkey-{ref["env"]}.DEMO_EXTRA',
                                       value="PRIVATE_ADDED"))
        assert payload == expected
    root = Path(__file__).resolve().parents[1]
    result = subprocess.run(["cargo", "test", "--locked", "--offline",
                             "--manifest-path", "devkey/Cargo.toml", "--bin", "devkey",
                             "bitwarden_create_matches_shipkey_note_layout"],
                            cwd=root, capture_output=True, check=True)
    assert b"1 passed; 0 failed" in result.stdout


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 3:
        sys.exit("Run as a regular user: python3 -I checks/shipkey-bw-create.py BUN SHIPKEY_CHECKOUT")
    with tempfile.TemporaryDirectory() as directory:
        compare(Path(sys.argv[1]).resolve(strict=True), Path(sys.argv[2]).resolve(strict=True),
                Path(directory))
    print("Verified 156 single-field and 156 combined Secure Note layouts against ShipKey. DevKey replaces the template note with a receipt.")
