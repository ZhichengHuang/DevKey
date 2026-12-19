"""Optional differential test against a trusted, dependency-ready ShipKey checkout."""
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import uuid

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
STAGES = ("dev", "test_2", "prod")
bw_check = runpy.run_path(str(Path(__file__).with_name("bw-list.py")))
selection = runpy.run_path(str(Path(__file__).with_name("vault-selection.py")))

# Exercise upstream's list API and CLI. These snippets only call the
# reference implementation. No production code or credentials are involved.
BACKENDS = """
import {OnePasswordBackend} from "./packages/core/src/backends/onepassword.ts";
import {BitwardenBackend} from "./packages/core/src/backends/bitwarden.ts";
const results = [];
for (const backend of [new OnePasswordBackend(), new BitwardenBackend()]) {
    if (process.env.ALL) {
        results.push(await backend.list(undefined, undefined, "Demo Vault"));
        continue;
    }
    for (const env of ["dev", "test_2", "prod"]) {
        results.push(await backend.list("example-devkey", env, "Demo Vault"));
    }
}
console.log(JSON.stringify(results));
"""
LIST = """
import {listCommand} from "./src/commands/list.ts";
const args = process.env.ALL ? ["--all"] : ["-e", process.env.STAGE];
await listCommand.parseAsync([...args, process.env.REPO], {from:"user"});
"""


DETECT = """
import {detectEnvFile} from "./src/env-writer.ts";
console.log(await detectEnvFile(process.env.REPO, process.env.STAGE));
"""


def fixtures(root):
    op, bw = [], []
    for i, (title, key, ref, custom) in enumerate(selection["ROWS"]):
        op.append(dict(id=str(i), title=ref.split("/")[3]))
        stages = (*STAGES, "unrelated")
        fields = [dict(label=key, section=dict(label=f"example-devkey-{stage}")) for stage in stages]
        fields.extend([dict(label="IGNORED", section=dict(label="other-prod")), dict(label="ignore")])
        (root / f"fields-{i}.json").write_text(json.dumps(dict(fields=fields)))
        names = [dict(name=custom.replace("-dev.", f"-{stage}.")) for stage in stages]
        names.extend([dict(name="other-prod.IGNORED"), dict(name="invalid")])
        bw.append(dict(id=str(uuid.UUID(int=i+1)), name=title, type=2,
                       folderId=bw_check["FOLDER"],
                       fields=[dict(n, type=1, value="CANARY") for n in names]))
    (root / "op.json").write_text(json.dumps(op))
    (root / "bw.json").write_text(json.dumps(bw))
    for command, body in [
        ("op", """case "$1 $2" in
"account list") echo '[{"id":"fixture"}]';;
"item list") /bin/cat "$HOME/op.json";;
"item get") /bin/cat "$HOME/fields-$3.json";;
*) exit 1;;
esac"""),
        ("bw", """case "$1 ${2-}" in
"--version ") echo "fixture";;
"status ") echo '{"status":"unlocked"}';;
"list folders") echo '[{"id":"FOLDER_ID","name":"Demo Vault"}]';;
"list items") /bin/cat "$HOME/bw.json";;
*) exit 1;;
esac""".replace("FOLDER_ID", bw_check["FOLDER"])),
    ]:
        executable = root / command
        executable.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
        executable.chmod(0o700)


def compare(helper, bun, checkout, root):
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", REVISION, "--",
                    "packages", "src", "package.json", "bun.lock"], cwd=checkout, check=True)
    fixtures(root)

    def upstream(code, **extra):
        # PATH contains ONLY our stubs. Never fall back to installed vault clients.
        return subprocess.check_output([bun, "--no-env-file", "--no-install", "-e", code],
                                       cwd=checkout, env=dict(PATH=str(root), HOME=str(root), **extra),
                                       timeout=90)

    def detect(work, env):
        return upstream(DETECT, REPO=str(work), STAGE=env).decode().strip()

    results = json.loads(upstream(BACKENDS))
    batches = json.loads(upstream(BACKENDS, ALL="1"))
    assert len(results) == 6 and len(batches) == 2
    for i, inventory in enumerate(results):
        work = root / str(i)
        work.mkdir(mode=0o700)
        kind = "1password" if i < 3 else "bitwarden"
        env = STAGES[i % 3]
        assert len(inventory) == 52
        selection["verify"](helper, work, kind, env, inventory)
        if kind == "1password":
            selection["verify_pull"](helper, work, env, inventory, detect)
        if env == "dev":
            selection["verify_all"](helper, work, kind, batches[i // 3],
                                    upstream(LIST, ALL="1", REPO=str(work)))
        if kind == "bitwarden":
            # Feed the same CLI input to both backends. Verify the grouping
            # against the actual upstream output, including bracketed names.
            home = root / ("bw-" + env)
            home.mkdir(mode=0o700)
            config = dict(bw_check["CONFIG"], providers={
                r["provider"]: {"fields": [r["field"]]} for r in inventory})
            checked = bw_check["verify"](helper, home, json.loads((root / "bw.json").read_bytes()),
                                         stage=env, config=config)
            assert checked["matchedFields"] == checked["requiredFields"] == len(inventory)
            assert checked["additionalEntries"] == 0
        text = upstream(LIST, STAGE=env, REPO=str(work))
        assert text.startswith(b"Found 52 keys:\n\n") and text.count(b"    ") == 52
        res = subprocess.run([helper, "vault", "inventory", env, "--shipkey-list"],
                             cwd=work, env={}, input=text, capture_output=True, check=True, timeout=10)
        assert not res.stderr and b"DEMO_" not in res.stdout
        report = json.loads(res.stdout)
        assert report["matchedFields"] == 52 and not report["vaultNameCompared"]


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 4:
        sys.exit("Run as a regular user: python3 -I checks/shipkey-list.py HELPER BUN SHIPKEY_CHECKOUT")
    paths = [Path(p).resolve(strict=True) for p in sys.argv[1:]]
    with tempfile.TemporaryDirectory() as d:
        compare(*paths, Path(d))
    print("Verified 12 original ShipKey detectEnvFile choices and 624 reference placements.")
    print("Verified 520 original ShipKey API and list --all entries across two synthetic inventories.")
    print("Verified original ShipKey list API and CLI with six synthetic inventories and 312 entries.")
    print("Verified 156 Bitwarden field placements directly against ShipKey list in three environments.")
