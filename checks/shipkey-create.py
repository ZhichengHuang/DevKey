"""Run ShipKey's new item through the same synthetic receiver as the Rust test."""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
UPSTREAM = """
import {mergeConcealedFields, itemTitle} from "./packages/core/src/backends/onepassword.ts";
const name = itemTitle("Test (Provider)");
console.log(JSON.stringify(mergeConcealedFields(null, name, "demo-dev",
    [{field:"KEY_NAME", value:"SYNTHETIC_123"}])));
"""


def compare(bun, checkout, directory):
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", REVISION, "--",
                    "packages", "src", "package.json", "bun.lock"], cwd=checkout, check=True)
    env = dict(PATH=str(directory), HOME=str(directory))
    payload = subprocess.check_output([bun, "--no-env-file", "--no-install", "-e", UPSTREAM],
                                      cwd=checkout, env=env, timeout=30)
    item = json.loads(payload)
    section, = item["sections"]
    field, = item["fields"]
    assert field["section"] == section and section["id"] != field["id"]
    # Only IDs and DevKey's reconciliation tag differ in this new-item case.
    for part in (field, section):
        assert re.fullmatch(r"[a-z2-7]{13}", part["id"])
        part["id"] *= 2
    field["section"]["id"] = section["id"]
    marker = "devkey-00000000-0000-4000-8000-000000000000"
    item["tags"] = [marker]
    fixture = Path(__file__).resolve().parents[1] / "devkey/src/scan/project/vault/op/fixture.py"
    child = directory / "simulated-op"
    shutil.copyfile(fixture, child)
    env["OP_BIOMETRIC_UNLOCK_ENABLED"] = "true"
    subprocess.run([sys.executable, "-I", str(child), "--account", "a"*26,
                    "--cache=false", "--format=json", "item", "create", "--vault", "c"*26, "-"],
                   input=json.dumps(item).encode(), cwd="/", env=env, check=True,
                   capture_output=True, timeout=10)
    assert (directory / "tag").read_text() == marker
    assert (directory / "calls").read_text() == "C"


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 3:
        sys.exit("Run as a regular user: python3 -I checks/shipkey-create.py BUN SHIPKEY_CHECKOUT")
    with tempfile.TemporaryDirectory() as d:
        compare(*(Path(p).resolve(strict=True) for p in sys.argv[1:]), Path(d))
    print("Verified ShipKey 5f0f7d6 new concealed field against the shared synthetic receiver.")
