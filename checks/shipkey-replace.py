"""Compare ShipKey's dedicated field update with the Rust test receiver."""
import json
import re
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
UPSTREAM = """
import {mergeConcealedFields} from "./packages/core/src/backends/onepassword.ts";
const current = JSON.parse(await Bun.stdin.text());
const next = mergeConcealedFields(current, current.title, "demo-dev",
    [{field:"KEY_NAME", value:"SYNTHETIC_NEW_42"}]);
console.log(JSON.stringify(next));
"""


def compare(bun, checkout, directory, scenario=None):
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", REVISION, "--",
                    "packages", "src", "package.json", "bun.lock"], cwd=checkout, check=True)
    env = dict(PATH=str(directory), HOME=str(directory))
    fixture = Path(__file__).resolve().parents[1] / "devkey/src/scan/project/vault/op/replace/fixture.py"
    if scenario:
        fixture = fixture.with_name("fields_fixture.py")
        (directory / "scenario").write_text(scenario)
    child = directory / "simulated-op"
    shutil.copyfile(fixture, child)

    def invoke(command, payload=b""):
        result = subprocess.run([sys.executable, "-I", str(child), "--account", "a"*26,
                                 "--cache=false", "--format=json", "item", command, "d"*26,
                                 "--vault", "c"*26], cwd="/", env=dict(env, OP_BIOMETRIC_UNLOCK_ENABLED="true"),
                                input=payload, capture_output=True, check=True, timeout=10)
        return result.stdout

    current = invoke("get")
    next_item = subprocess.check_output([bun, "--no-env-file", "--no-install", "-e", UPSTREAM],
                                        cwd=checkout, env=env, input=current, timeout=30)
    expected = json.loads(current)
    if scenario:
        candidate = json.loads(next_item)
        assert expected["fields"][1]["value"] == "SYNTHETIC_STAGE"
        assert expected["fields"][1] == candidate["fields"][1]
        assert candidate["fields"][-1]["section"]["label"] == "demo-dev"
        assert candidate["fields"][-1]["value"] == "SYNTHETIC_NEW_42"
        invoke("edit", next_item)
        candidate["version"] += 1
        assert json.loads(invoke("get")) == candidate
        assert (directory / "calls").read_text() == "GEG"
        return
    assert expected["fields"][1]["value"] == "SYNTHETIC_OLD_42"
    expected["fields"][1]["value"] = "SYNTHETIC_NEW_42"
    assert json.loads(next_item) == expected
    invoke("edit", next_item)
    expected["version"] += 1
    assert json.loads(invoke("get")) == expected
    assert (directory / "calls").read_text() == "GEG"


BATCH = """
import {mergeConcealedFields, itemTitle} from "./packages/core/src/backends/onepassword.ts";
const rows=JSON.parse(await Bun.stdin.text());
const result=rows.map(({title, field, item})=>{
  if (item.title !== itemTitle(title)) throw new Error("title");
  return mergeConcealedFields(item, item.title, item.sections[0].label, [
    {field, value:"SYNTHETIC_CHANGE"}, {field:"EXTRA",value:"SYNTHETIC_EXTRA"}]);
});
console.log(JSON.stringify(result));
"""


def batches(bun, checkout, directory):
    # Same input, field order, metadata and expected output as the Rust
    # op_push_matches_shipkey_combined_fields test. Only the added ID varies.
    table = Path(__file__).resolve().parent / "fixtures/vault.tsv"
    rows = []
    for stage in ("dev", "test_2", "prod"):
        for line in table.read_text().splitlines():
            title, field, reference, _ = line.split("\t")
            section = dict(id="s"*13, label="example-devkey-" + stage)
            item = dict(title=reference.split("/")[3], id="d"*26, version=7, category="API_CREDENTIAL",
                        vault=dict(id="c"*26, name="Demo Vault"), tags=["test-tag"], favorite=True,
                        updated_at="2026-01-01", sections=[section], fields=[
                            dict(id="notesPlain", label="notesPlain", type="STRING", purpose="NOTES"),
                            dict(id="f"*13, label=field, type="CONCEALED", section=section,
                                 value="SYNTHETIC_OLD_42")])
            rows.append(dict(title=title, field=field, item=item))
    payload = subprocess.check_output([bun, "--no-env-file", "--no-install", "-e", BATCH],
                                      cwd=checkout, env=dict(PATH=str(directory), HOME=str(directory)),
                                      input=json.dumps(rows).encode(), timeout=30)
    results = json.loads(payload)
    assert len(rows) == len(results) == 156
    for case, result in zip(rows, results):
        expected = case["item"]
        expected["fields"][1]["value"] = "SYNTHETIC_CHANGE"
        added = result["fields"][2]["id"]
        assert re.fullmatch("[a-z2-7]{13}", added) and added not in ("s"*13, "f"*13)
        expected["fields"].append(dict(id=added, label="EXTRA", type="CONCEALED",
                                       value="SYNTHETIC_EXTRA", section=expected["sections"][0]))
        assert result == expected


MANY = """
import {OnePasswordBackend} from "./packages/core/src/backends/onepassword.ts";
await new OnePasswordBackend().writeMany(JSON.parse(await Bun.stdin.text()));
"""


def many(bun, checkout, directory, creating=False, mixed=None):
    # Only the shared synthetic receiver and cat are on PATH. The official CLI
    # must never be discovered, even when the host already has an account.
    src = Path(__file__).resolve().parents[1] / "devkey/src/scan/project/vault/op/replace/batch_push/many/fixture.py"
    if creating:
        src = src.parent.parent / "create/fixture.py"
    op = directory / "op"
    shutil.copyfile(src, op)
    op.chmod(0o700)
    (directory / "cat").symlink_to("/bin/cat")
    rows = [dict(ref=dict(project="demo", env="dev", vault="Demo Vault", provider=name, field=key),
                 value="SYNTHETIC_" + key) for name, key in [("Test Provider", "KEY_NAME"), ("Beta", "SECOND")]]
    if creating:
        rows.append(dict(ref=dict(project="demo", env="dev", vault="Demo Vault", provider="Test Provider", field="EXTRA"),
                         value="SYNTHETIC_EXTRA"))
    if mixed:
        (directory / "mixed").touch()
        if mixed == "ec":
            rows[0], rows[1] = rows[1], rows[0]
    subprocess.run([bun, "--no-env-file", "--no-install", "-e", MANY], cwd=checkout,
                   env=dict(PATH=str(directory), HOME=str(directory)), input=json.dumps(rows).encode(),
                   check=True, timeout=30)
    if mixed:
        assert (directory / "order").read_text() == mixed
    if creating:
        assert len(json.loads((directory / "items").read_text())) == 2
    else:
        assert (directory / "written").read_text() == "de"


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 3:
        sys.exit("Run as a regular user: python3 -I checks/shipkey-replace.py BUN SHIPKEY_CHECKOUT")
    with tempfile.TemporaryDirectory() as d:
        compare(*(Path(p).resolve(strict=True) for p in sys.argv[1:]), Path(d))
    print("Verified ShipKey 5f0f7d6 replacement against the shared receiver with unchanged IDs and metadata.")
    for scenario in ("update", "add", "section"):
        with tempfile.TemporaryDirectory() as d:
            compare(*(Path(p).resolve(strict=True) for p in sys.argv[1:]), Path(d), scenario)
    print("Verified ShipKey 5f0f7d6 field update, field addition and section addition against the shared receiver.")
    with tempfile.TemporaryDirectory() as d:
        batches(*(Path(p).resolve(strict=True) for p in sys.argv[1:]), Path(d))
    print("Verified 156 combined 1Password updates and additions against ShipKey 5f0f7d6.")
    with tempfile.TemporaryDirectory() as d:
        many(*(Path(p).resolve(strict=True) for p in sys.argv[1:]), Path(d))
    print("Verified ShipKey 5f0f7d6 writeMany against the same two whole items, order and stdin pipes.")
    with tempfile.TemporaryDirectory() as d:
        many(*(Path(p).resolve(strict=True) for p in sys.argv[1:]), Path(d), creating=True)
    print("Verified ShipKey 5f0f7d6 writeMany creates two ordered items from three interleaved fields.")

    for order in ("ce", "ec"):
        with tempfile.TemporaryDirectory() as d:
            many(*(Path(p).resolve(strict=True) for p in sys.argv[1:]), Path(d), creating=True, mixed=order)
    print("Verified ShipKey 5f0f7d6 mixed writeMany in both orders, with the staging section unchanged.")
