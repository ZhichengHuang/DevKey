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
for (const {dir, file, env, ref, value, template, fields} of rows) {
  const entries = fields ?? [{key:"KEY_NAME",value,ref}];
  const group = {files:[{path:file, isTemplate:template, vars:entries.map(({key,value})=>({key,value}))}]};
  const refs = new Map(entries.map(({key,value,ref})=>[key,{value,ref}]));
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
        for value in ("KEY_NAME", "EXTRA_KEY", "SYNTHETIC", "Demo Vault", "Test Provider", "UNRELATED", "op://", str(root)):
            assert value.encode() not in out.stdout + out.stderr
        if not success:
            assert not out.stdout
            return
        return json.loads(out.stdout)

    batch = root / "batch"
    batch.mkdir(mode=0o700)
    names = ["KEY_NAME"] + [f"EXTRA_KEY_{i}" for i in range(1, 9)]
    config = dict(project="demo", vault="Demo Vault", providers={
        "Test Provider": dict(fields=names + ["MISSING"]), "Other": dict(fields=["UNRELATED"])})
    (batch / "shipkey.json").write_text(json.dumps(config))
    file = batch / ".env.dev"
    contents = "".join(f"{key}='SYNTHETIC_{i}'\n" for i, key in enumerate(names)) + "UNRELATED=local\n"
    file.write_text(contents)
    file.chmod(0o600)
    prefix = ["reference-plan", "dev", "KEY_NAME", file.name]
    for n in range(2, 9):
        args = [*prefix, "--also", *reversed(names[1:n])]
        result = run(batch, args, True)
        assert result == dict(lines=[1, *range(n, 1, -1)], selected=n, otherLiterals=10 - n,
                              changed=False, vaultChecked=False, sharedFile=False)
    for extra in ([], ["KEY_NAME"], ["key_name"], ["MISSING"], ["UNRELATED"],
                  [names[1], names[1]], names[1:], [names[1], "--also", names[2]]):
        run(batch, [*prefix, "--also", *extra], False)
    run(batch, [*prefix, names[1]], False)
    grouped = ["reference-plan-many", "dev", file.name]
    for rest in ([], ["--item", "KEY_NAME"], ["KEY_NAME", "--item", "UNRELATED"],
                 ["--item", "--item", "UNRELATED"], ["--item", "KEY_NAME", "--item"],
                 ["--item", "KEY_NAME", "--item", names[1]], ["--item", "KEY_NAME", "--item", "KEY_NAME"],
                 ["--item", "KEY_NAME", "UNRELATED", "--item", names[1]],
                 ["--item", *names, "--item", "UNRELATED"],
                 ["--item", "KEY_NAME", "--item", "UNRELATED", "--also", names[1]]):
        run(batch, [*grouped, *rest], False)
    plan = run(batch, [*grouped, "--item", "UNRELATED", "--item", *names[:8]], True)
    assert plan == dict(items=2, selected=9, lines=[10, *range(1, 9)], otherLiterals=1,
                        sharedFile=False, changed=False, vaultChecked=False)
    assert file.read_text() == contents
    for value in ("", "$EXPAND", "op://demo/foo/bar", "a b", "x\nextra_key_1=b"):
        bad = contents.replace("'SYNTHETIC_1'", value)
        file.write_text(bad)
        run(batch, [*prefix, "--also", names[1]], False)
        assert file.read_text() == bad
    assert len(list(batch.iterdir())) == 2
    print("Verified 2 to 8 fields per private reference plan and rejected 14 invalid selections or inputs.")

    # Compare canonical assignments separately from CRLF/comment preservation.
    groups = []
    for n in range(2, 9):
        folder = root / f"fields-{n}"
        folder.mkdir(mode=0o700)
        selected = dict(config, providers={"Test Provider": dict(fields=names[:n])})
        (folder / "shipkey.json").write_text(json.dumps(selected))
        path = folder / file.name
        fields = [dict(key=k, value=f"SYNTHETIC_{i}", ref=f"op://Demo Vault/Test Provider/demo-dev/{k}")
                  for i, k in enumerate(names[:n])]
        path.write_text("".join(f"{f['key']}={f['value']}\n" for f in fields))
        path.chmod(0o600)
        plan = run(folder, [*prefix, "--also", *names[1:n]], True)
        assert plan["lines"] == list(range(1, n + 1)) and plan["otherLiterals"] == 0
        groups.append(dict(dir=str(folder), file=file.name, env="dev", template=False, fields=fields))
    for n in range(2, 10):
        folder = root / f"items-{n}"
        folder.mkdir(mode=0o700)
        providers = {f"Test Provider {i}": dict(fields=[k]) for i, k in enumerate(names[:n])}
        (folder / "shipkey.json").write_text(json.dumps(dict(config, providers=providers)))
        fields = [dict(key=k, value=f"SYNTHETIC_{i}", ref=f"op://Demo Vault/Test Provider {i}/demo-dev/{k}")
                  for i, k in enumerate(names[:n])]
        path = folder / file.name
        source = "".join(f"{f['key']}={f['value']}\n" for f in fields)
        path.write_text(source)
        path.chmod(0o600)
        args = [*grouped, *(arg for key in reversed(names[:n]) for arg in ["--item", key])]
        plan = run(folder, args, n <= 8)
        assert path.read_text() == source and len(list(folder.iterdir())) == 2
        if n <= 8:
            assert plan == dict(items=n, selected=n, lines=list(range(n, 0, -1)), otherLiterals=0,
                                sharedFile=False, changed=False, vaultChecked=False)
            groups.append(dict(dir=str(folder), file=file.name, env="dev", template=False, fields=fields))
    if tools:
        assert upstream(*tools, groups) == [[file.name]] * len(groups)
    for group in groups:
        path = Path(group["dir"]) / file.name
        expected = "".join(f"{f['key']}={f['ref']}\n" for f in group["fields"])
        if not tools:
            path.write_text(expected)
        assert path.read_text() == expected
        result = run(path.parent, ["inspect", "dev", file.name], True)
        assert result["matchedReferences"] == len(group["fields"])
        assert not result["vaultAccessed"] and not result["valuesVerified"]
    if tools:
        print("Compared 7 multi-field and 7 multi-item reference groups (70 assignments) with ShipKey 5f0f7d6.")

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
