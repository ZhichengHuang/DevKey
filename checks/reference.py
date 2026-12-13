"""Check reference planning against synthetic files. Optionally run trusted upstream code."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

REVISION = "5f0f7d66e8a4251d68caacafb2fad9ce3c90c8ac"
ADAPTER = """
import {replaceWithReferences} from "./src/commands/push.ts";
const rows = JSON.parse(await Bun.stdin.text());
const results = [];
for (const {dir, file, env, ref, value, template} of rows) {
  const group = {files:[{path:file, isTemplate:template, vars:[{key:"KEY_NAME", value}]}]};
  const refs = new Map([["KEY_NAME",{value:"SYNTHETIC_42",ref}]]);
  results.push(await replaceWithReferences(dir,{groups:[group]},env,refs));
}
console.log(JSON.stringify(results));
"""


def upstream(bun, checkout, rows):
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", REVISION, "--",
                    "packages", "src", "package.json", "bun.lock"], cwd=checkout, check=True)
    with tempfile.TemporaryDirectory() as home:
        raw = subprocess.check_output([bun, "--no-env-file", "--no-install", "-e", ADAPTER],
                                      cwd=checkout, env=dict(PATH=home, HOME=home),
                                      input=json.dumps(rows).encode(), timeout=60)
    return json.loads(raw)


def cases():
    for env, tag in [("dev", "development"), ("prod", "production"), ("staging", "staging")]:
        for prefix in (".env", ".dev.vars"):
            other = "development" if env == "prod" else "production"
            for suffix in ["", ".local", "." + tag, "." + tag + ".local", "." + other, ".example"]:
                for quote in ("", "'", '"'):
                    for label in ("", "export "):
                        yield env, prefix + suffix, not suffix or suffix == ".local", quote, label, suffix not in ("." + other, ".example")


def verify(helper, root, tools):
    def run(folder, args, success):
        out = subprocess.run([helper, "vault", *args], cwd=folder, env={}, capture_output=True,
                             stdin=subprocess.DEVNULL, timeout=10)
        assert out.returncode == (0 if success else 1)
        for value in ("KEY_NAME", "SYNTHETIC", "Demo Vault", "op://", str(root)):
            assert value.encode() not in out.stdout + out.stderr
        if not success:
            assert not out.stdout
            return
        return json.loads(out.stdout)

    rows = []
    allowed = []
    config = dict(project="demo", vault="Demo Vault", providers={"Test Provider": dict(fields=["KEY_NAME"])})
    for i, (env, file, shared, quote, label, ok) in enumerate(cases()):
        folder = root / str(i)
        folder.mkdir(mode=0o700)
        (folder / "shipkey.json").write_text(json.dumps(config))
        path = folder / file
        value = "SYNTHETIC_42"
        content = f"# preserved\n{label}KEY_NAME={quote}{value}{quote}\n"
        path.write_text(content)
        path.chmod(0o600)
        report = run(folder, ["reference-plan", env, "KEY_NAME", file], ok)
        if ok:
            assert report == dict(line=2, otherLiterals=0, changed=False, vaultChecked=False, sharedFile=shared)
        assert path.read_text() == content and len(list(folder.iterdir())) == 2
        rows.append(dict(dir=str(folder), env=env, file=file, value=value, template=file.endswith(".example"),
                         ref=f"op://Demo Vault/Test Provider/demo-{env}/KEY_NAME", label=label, content=content))
        allowed.append(ok)
    assert sum(allowed) == 144 and len(rows) == 216
    if tools:
        changes = upstream(*tools, rows)
    else:
        changes = [[r["file"]] if ok else [] for r, ok in zip(rows, allowed)]
    for row, paths, ok in zip(rows, changes, allowed, strict=True):
        path = Path(row["dir"]) / row["file"]
        if ok:
            expected = f'# preserved\n{row["label"]}KEY_NAME={row["ref"]}\n'
            if not tools:
                path.write_text(expected)
            assert paths == [row["file"]] and path.read_text() == expected
            result = run(path.parent, ["inspect", row["env"], row["file"]], True)
            assert result["matchedReferences"] == 1 and result["lines"] == [dict(line=2, state="reference")]
            assert not result["vaultAccessed"] and not result["valuesVerified"]
            run(path.parent, ["reference-plan", row["env"], "KEY_NAME", row["file"]], False)
        else:
            assert not paths and path.read_text() == row["content"]
    if tools:
        print("Compared 216 reference scopes with ShipKey 5f0f7d6 replaceWithReferences.")
    print("Verified 144 reference plans and stored mappings plus 72 excluded files without vault access.")


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) not in (2, 4):
        sys.exit("Run as a regular user with HELPER [BUN TRUSTED_SHIPKEY_CHECKOUT].")
    with tempfile.TemporaryDirectory() as tmp:
        verify(Path(sys.argv[1]).resolve(strict=True), Path(tmp), [Path(a).resolve(strict=True) for a in sys.argv[2:]])
