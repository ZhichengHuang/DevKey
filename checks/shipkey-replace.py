"""Compare ShipKey's dedicated field update with the Rust test receiver."""
import json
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
