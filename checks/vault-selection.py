"""Recheck SecretRef placement and template selection without reading a user vault."""
import json
from pathlib import Path
import stat
import subprocess
import sys
import tempfile

FIXTURE = Path(__file__).with_name("fixtures") / "vault.tsv"
ROWS = [s.split("\t") for s in FIXTURE.read_text().splitlines()]


def expected(backend, env):
    return [dict(vault="Demo Vault", provider=op.split("/")[3] if backend == "1password" else title,
                 project="example-devkey", env=env, field=field) for title, field, op, _ in ROWS]


def verify(helper, root, backend, env, inventory):
    def write(name, data):
        p = root / name
        p.write_text(data)
        p.chmod(0o600)
        return p

    def run(*args, data=None, success=True):
        payload = data if isinstance(data, bytes) else (b"" if data is None else json.dumps(data).encode())
        result = subprocess.run([helper, *args], input=payload,
                                env={}, cwd=root, capture_output=True, timeout=10)
        assert result.returncode == (0 if success else 1), args[:2]
        assert not any(word in result.stdout + result.stderr
                       for word in (b"op://", b"example-devkey", b"Demo Vault", b"DEMO_", b"CANARY"))
        return json.loads(result.stdout)

    config = dict(project="example-devkey", vault="Demo Vault", backend=backend,
                  providers={name: dict(fields=[field]) for name, field, _, _ in ROWS})
    source = write("shipkey.json", json.dumps(config))
    assert inventory == expected(backend, env)
    result = run("vault", "inventory", env, data=inventory[::-1])
    assert result["matchedFields"] == result["requiredFields"] == len(ROWS)
    assert not result["sourceVerified"] and not result["changed"] and not result["valuesVerified"]
    assert result["vaultNameCompared"]
    grouped = f"Found {len(inventory)} keys:\n\n" + "".join(
        f'  {row["provider"]} (example-devkey.{env})\n    · {row["field"]}\n'
        for row in inventory)
    text = run("vault", "inventory", env, "--shipkey-list", data=grouped.encode())
    assert text == dict(result, vaultNameCompared=False)
    # The last item has an intentionally different title on the two backends.
    different = inventory[:-1] + [dict(inventory[-1], provider="Not This Item")]
    bad = run("vault", "inventory", env, data=different, success=False)
    ordered = sorted(r["field"] for r in inventory)
    assert bad["wrongItemPositions"] == [ordered.index(inventory[-1]["field"]) + 1]
    assert bad["matchedFields"] == len(ROWS) - 1

    chosen = inventory[1::2]
    name = f".env.{env}.example"
    template = write(name, "# CANARY\r\n" + "".join(f'export {r["field"]}=""\r\n' for r in chosen))
    data = template.read_bytes()
    selected = run("vault", "select", env, name)
    assert selected["items"] == selected["selected"] == selected["omitted"] == 26
    assert selected["created"] and not selected["vaultAccessed"]
    assert run("vault", "select-check", env, name)["checked"]
    suffix = "refs" if backend == "1password" else "fields.json"
    dest = root / f".devkey-{env}.selected.{suffix}"
    assert stat.S_IMODE(dest.stat().st_mode) == 0o600
    assert "CANARY" not in dest.read_text()
    if backend == "1password":
        refs = {field: op.replace("-dev/", f"-{env}/") for _, field, op, _ in ROWS}

        def render(entries):
            return "".join(f'{r["field"]}="{refs[r["field"]]}"\n'
                           for r in sorted(entries, key=lambda r: r["field"]))

        assert dest.read_text() == render(chosen)
        local = write(f".env.{env}", render(inventory))
        assert run("scan", "--check", local.name)["checkPassed"]
        report = run("vault", "inspect", env, local.name)
        assert report["matchedReferences"] == len(ROWS)
        assert report["lines"] == [dict(line=i+1, state="reference") for i in range(len(ROWS))]
        local.write_text(render(inventory).replace(f"-{env}/", "-wrong/"))
        report = run("vault", "inspect", env, local.name, success=False)
        assert not report["matchedReferences"] and all(r["state"] == "wrongReference" for r in report["lines"])
    else:
        result = json.loads(dest.read_text())
        assert result == dict(version=1, backend=backend, folder="Demo Vault", fields=sorted([
            dict(item=title, field=field, customField=bw.replace("-dev.", f"-{env}."))
            for title, field, _, bw in ROWS[1::2]], key=lambda r: r["field"]))
    assert source.read_text() == json.dumps(config) and template.read_bytes() == data
    assert not (root / f".devkey-{env}.{suffix}").exists()


def verify_all(helper, root, backend, inventory, text):
    stages = ("prod", "dev", "test_2")
    assert len(inventory) == 260
    assert text.startswith(b"Found 260 keys:\n\n")

    def run(args, data, success):
        result = subprocess.run([helper, "vault", *args], input=data, env={}, cwd=root,
                                capture_output=True, timeout=10)
        assert result.returncode == (0 if success else 1), args
        assert not any(word in result.stdout + result.stderr for word in
                       (b"example-devkey", b"Demo Vault", b"DEMO_", b"IGNORED", b"unrelated", b"other"))
        return result.stdout

    for flags, data in [([], json.dumps(inventory).encode()), (["--shipkey-list"], text)]:
        assert not run(["inventory", "dev", *flags], data, False)
        result = json.loads(run(["inventory-all", *stages, *flags], data, True))
        assert result["completeEnvironments"] == len(result["environments"]) == 3
        assert result["ignoredEntries"] == 104 and result["vaultNameCompared"] == (not flags)
        assert not result["sourceVerified"] and not result["valuesVerified"] and not result["changed"]
        for i, scope in enumerate(result["environments"], 1):
            assert scope["position"] == i and scope["backend"] == backend
            assert scope["matchedFields"] == scope["requiredFields"] == scope["observedEntries"] == 52
            assert scope["vaultNameCompared"] == (not flags)

    # Keep all names and placements intact but move a whole stage to another project.
    moved = [dict(r, project="other") if r["env"] == "dev" else r for r in inventory]
    report = json.loads(run(["inventory-all", *stages], json.dumps(moved).encode(), False))
    assert report["completeEnvironments"] == 2 and report["ignoredEntries"] == 156
    assert report["environments"][1]["missingPositions"] == list(range(1, 53))


def verify_pull(helper, root, env, inventory, detect=None):
    expected_refs = {field: op.replace("-dev/", f"-{env}/") for _, field, op, _ in ROWS}
    data = json.dumps(inventory).encode()
    for i, marker in enumerate((None, "wrangler.toml", "wrangler.jsonc", "wrangler.json")):
        work = root / f"pull-{i}"
        work.mkdir(mode=0o700)
        (work / "shipkey.json").write_bytes((root / "shipkey.json").read_bytes())
        if marker:
            (work / marker).write_text("")
        suffix = {"dev": "development", "prod": "production"}.get(env, env)
        target = ((".dev.vars" if env == "dev" else f".dev.vars.{suffix}")
                  if marker else f".env.{suffix}.local")
        if detect is not None:
            assert detect(work, env) == target

        def run(*args):
            proc = subprocess.run([helper, "vault", *args], input=data, cwd=work,
                                  env={}, capture_output=True, timeout=10, check=True)
            assert not proc.stderr and b"DEMO_" not in proc.stdout and b"op://" not in proc.stdout
            report = json.loads(proc.stdout)
            assert report["ready"] and report["target"] == target
            assert not report["vaultAccessed"] and not report["valuesVerified"]
            assert report["inventory"]["matchedFields"] == 52
            return report

        before = set(work.iterdir())
        assert not run("pull-plan", env)["created"] and set(work.iterdir()) == before
        assert run("pull-refs", env, target)["created"]
        assert run("pull-check", env, target)["checked"]
        dest = work / target
        assert set(work.iterdir()) == before | {dest}
        assert stat.S_IMODE(dest.stat().st_mode) == 0o600
        assert dest.read_text() == "".join(f'{key}="{ref}"\n' for key, ref in sorted(expected_refs.items()))

        # Repeat on existing files, keeping the original and its metadata
        # in a separate sibling directory rather than the project.
        recovery = root / f"recovery-{i}"
        recovery.mkdir(mode=0o700)
        ordered = sorted(expected_refs.items())
        lines = ["# keep", "UNRELATED=CANARY"]
        lines += [f'export {k}="" # existing' for k, _ in ordered[:26]]
        lines += [f'{k}="{v}"' for k, v in ordered[26:39]]
        before = ("\r\n".join(lines) + "\r\n").encode()
        dest.write_bytes(before)
        original = dest.stat().st_ino
        plan = run("pull-merge-plan", env, target)
        assert plan["fillPositions"] == list(range(1, 27)) and plan["matchedReferences"] == 13
        assert plan["appendPositions"] == list(range(40, 53)) and not plan["changed"]
        assert run("pull-merge", env, target, str(recovery))["changed"]
        after = ["# keep", "UNRELATED=CANARY"]
        after += [f'export {k}="{v}" # existing' for k, v in ordered[:26]]
        after += [f'{k}="{v}"' for k, v in ordered[26:]]
        assert dest.read_bytes() == ("\r\n".join(after) + "\r\n").encode()
        assert (recovery / "DevKey.swap").read_bytes() == before
        if not marker:
            companion = work / ".dev.vars"
            companion.write_bytes(b"# keep\nUNRELATED=other\n")
            companion.chmod(0o600)
            saved = root / "secondary"
            saved.mkdir(mode=0o700)
            primary = dest.read_bytes()
            for action in ("pull-merge-plan", "pull-merge", "pull-merge-check", "pull-undo"):
                plan = action == "pull-merge-plan"
                args = [action, env, ".dev.vars"]
                if not plan:
                    args.append(str(saved))
                needs_names = plan or action == "pull-merge"
                result = subprocess.run([helper, "vault", *args, "--from", target], cwd=work,
                                        input=data if needs_names else b"", env={}, capture_output=True,
                                        timeout=10, check=True)
                report = json.loads(result.stdout)
                assert not result.stderr and all(w not in result.stdout for w in
                                                [b"DEMO_", b"CANARY", b"UNRELATED", b"op://"])
                assert report["target"] == ".dev.vars" and report["companionOf"] == target
                assert report["primaryChecked"] == needs_names and report["ready"]
                assert report["appendPositions"] == list(range(1, 53))
                assert dest.read_bytes() == primary
                assert stat.S_IMODE(companion.stat().st_mode) == 0o600
                content = "# keep\nUNRELATED=other\n"
                if action in ("pull-merge","pull-merge-check"):
                    content += "".join(f'{key}="{ref}"\n' for key, ref in ordered)
                assert companion.read_bytes() == content.encode()
        for name, action in (("pull-merge-check", "checked"), ("pull-undo", "restored")):
            proc = subprocess.run([helper, "vault", name, env, target, str(recovery)], cwd=work,
                                  env={}, input=b"", capture_output=True, timeout=10, check=True)
            result = json.loads(proc.stdout)
            assert result[action] and not proc.stderr and result["inventory"] is None
            assert b"DEMO_" not in proc.stdout and b"CANARY" not in proc.stdout
        assert dest.stat().st_ino == original and dest.read_bytes() == before

        # Select alternate fields from all three categories. The positions
        # remain relative to the full 52-field config. Other lines stay intact.
        template = work / ".env.example"
        fields = [key for key, _ in ordered[::2]]
        template.write_text("".join(f"{key}=\n" for key in reversed(fields)))
        template.chmod(0o600)
        scoped = list(lines)
        for pos in range(0, 26, 2):
            scoped[pos + 2] = after[pos + 2]
        scoped += after[42::2]
        pins = set()
        for mode in ("--template", "--fields"):
            partial = root / f"selected-{i}-{mode}"
            partial.mkdir(mode=0o700)
            flags = [mode, template.name] if mode == "--template" else [mode, *fields]
            selection = run("pull-merge-plan", env, target, *flags)
            assert selection["selectedPositions"] == list(range(1, 53, 2))
            assert selection["fillPositions"] == list(range(1, 27, 2))
            assert selection["matchedReferences"] == 7
            assert selection["appendPositions"] == list(range(41, 53, 2))
            pin = selection["selectionSha256"]
            assert len(pin) == 64 and pin not in pins and dest.read_bytes() == before
            pins.add(pin)
            args = [env, target, str(partial), *flags]
            confirm = [pin] if mode == "--template" else ["--sha256", pin]
            assert run("pull-merge", *args, *confirm)["changed"]
            assert dest.read_bytes() == ("\r\n".join(scoped) + "\r\n").encode()
            assert (partial / "DevKey.swap").read_bytes() == before
            for name, action in (("pull-merge-check", "checked"), ("pull-undo", "restored")):
                proc = subprocess.run([helper, "vault", name, *args], cwd=work, env={},
                                      input=b"", capture_output=True, timeout=10, check=True)
                assert not proc.stderr and not any(token in proc.stdout for token in
                                                   (b"DEMO_", b"CANARY", b"op://"))
                result = json.loads(proc.stdout)
                assert result[action] and result["selectedPositions"] == selection["selectedPositions"]
            assert dest.stat().st_ino == original and dest.read_bytes() == before
            if mode == "--template":
                template.unlink()


def verify_refresh(helper, root, env, inventory):
    """No vault access. Only the selected old references are replaceable."""
    work = root / "pull-0"
    config = json.loads((work / "shipkey.json").read_text())
    previous = work / "shipkey.previous.json"
    recovery = root / "old-references"
    recovery.mkdir(mode=0o700)
    target = next(work.glob(".env.*.local"))
    old_config = dict(config, vault="Previous Vault")
    provider, field, uri, _ = ROWS[0]
    second, third, fourth = ROWS[1:4]
    old_config["providers"]["Former Item"] = old_config["providers"].pop(provider)
    primary = uri.replace("-dev/", f"-{env}/")
    old = primary.replace("Demo Vault/OpenRouter", "Previous Vault/Former Item")
    assert old != primary
    others = [op.replace("-dev/", f"-{env}/") for _, _, op, _ in [second, third, fourth]]
    selected = [field, second[1], third[1]]
    flags = ["--refresh-refs", *selected]
    names = json.dumps(inventory).encode()

    def contents(before):
        a = old if before else primary
        b = others[0].replace("Demo Vault", "Previous Vault") if before else others[0]
        return (f"# CANARY\r\nexport {field} =  '{a}' # {old}\r\n"
                f'{second[1]}={b if before else json.dumps(b)}\t# keep\r\n'
                f'{third[1]}="{others[1]}"\r\n'
                f'{fourth[1]}=UNSELECTED_CANARY').encode()

    def invoke(action, *options, ok=True, data=names, dest=target, directory=recovery):
        plan = action == "pull-merge-plan"
        offline = action in ("pull-merge-check", "pull-undo")
        args = [helper, "vault", action, env, dest.name]
        if not plan:
            args.append(str(directory))
        original = dest.read_bytes()
        saved = {p.name: p.read_bytes() for p in directory.iterdir()}
        result = subprocess.run([*args, *options], input=b"" if offline else data, cwd=work,
                                env={}, capture_output=True, timeout=10)
        assert result.returncode == (0 if ok else 1), (action, result.returncode, result.stderr[:100])
        assert all(token not in result.stdout + result.stderr for token in
                   [b"CANARY", b"op://", b"DEMO_", b"Previous Vault", b"Former Item", b"Demo Vault"])
        if not ok or plan or action == "pull-merge-check":
            assert original == dest.read_bytes()
            assert saved == {p.name: p.read_bytes() for p in directory.iterdir()}
        if result.stdout:
            row = json.loads(result.stdout)
            assert not row["vaultAccessed"] and not row["valuesVerified"]
            return row

    before, after = contents(True), contents(False)
    target.write_bytes(before)
    inode = target.stat().st_ino
    plan = "pull-merge-plan"
    invoke(plan, *flags, ok=False)
    for invalid in [dict(old_config, project="another"), dict(old_config, backend="bitwarden"),
                    dict(old_config, providers={"Former Item": dict(fields=[field])})]:
        previous.write_text(json.dumps(invalid))
        previous.chmod(0o600)
        invoke(plan, *flags, ok=False)
    previous.write_text(json.dumps(old_config))
    previous.chmod(0o644)
    invoke(plan, *flags, ok=False)
    previous.chmod(0o600)
    previous.rename(work / "snapshot")
    previous.symlink_to("snapshot")
    invoke(plan, *flags, ok=False)
    previous.unlink()
    (work / "snapshot").rename(previous)
    for bad in [[], [field, field], [field, "--fields", second[1]]]:
        invoke(plan, "--refresh-refs", *bad, ok=False)
    assert invoke(plan, "--fields", *selected, ok=False)["conflictPositions"]
    assert not invoke(plan, *flags, ok=False, data=b"[]")["ready"]
    review = invoke(plan, *flags)
    assert len(review["refreshPositions"]) == 2 and review["matchedReferences"] == 1
    assert not review["appendPositions"] and not review["fillPositions"]
    pin = review["selectionSha256"]
    assert invoke(plan, "--refresh-refs", *reversed(selected))["selectionSha256"] == pin
    for opts in [flags, [*flags, "--sha256", "0"*64], ["--refresh-refs", field, "--sha256", pin]]:
        invoke("pull-merge", *opts, ok=False)
    write = [*flags, "--sha256", pin]
    for other in ["", "CANARY", old + "X", old.replace(f"-{env}/", "-wrong/"), others[2]]:
        target.write_bytes(before.replace(old.encode(), other.encode(), 1))
        blocked = invoke(plan, *flags, ok=False)
        assert blocked["conflictPositions"] and "selectionSha256" not in blocked
        invoke("pull-merge", *write, ok=False)
    target.write_bytes(before.replace(old.encode(), primary.encode(), 1))
    invoke("pull-merge", *write, ok=False)
    # A different valid old mapping, even with identical positions, needs a fresh review.
    previous.write_text(json.dumps(old_config).replace("Former Item", "Other Item"))
    target.write_bytes(before.replace(b"Former Item", b"Other Item"))
    assert invoke(plan, *flags)["selectionSha256"] != pin
    invoke("pull-merge", *write, ok=False)
    previous.write_text(json.dumps(old_config))
    target.write_bytes(before)
    assert invoke("pull-merge", *write)["changed"]
    assert target.read_bytes() == after and (recovery / "DevKey.swap").read_bytes() == before
    assert invoke("pull-merge-check", *flags)["checked"]
    assert not invoke(plan, *flags, ok=False)["ready"]
    previous.write_text(json.dumps(dict(old_config, rotation={})))
    invoke("pull-undo", *flags, ok=False)
    previous.write_text(json.dumps(old_config))
    target.write_bytes(after + b"\n")
    invoke("pull-undo", *flags, ok=False)
    target.write_bytes(after)
    secondary = work / ".dev.vars"
    secondary.write_bytes(before)
    saved = root / "refresh-secondary"
    saved.mkdir(mode=0o700)
    opts = dict(dest=secondary, directory=saved)
    source = ["--from", target.name]
    second_pin = invoke(plan, *flags, *source, **opts)["selectionSha256"]
    assert second_pin != pin
    invoke("pull-merge", *write, *source, ok=False, **opts)
    assert invoke("pull-merge", *flags, "--sha256", second_pin, *source, **opts)["changed"]
    assert secondary.read_bytes() == after
    assert invoke("pull-undo", *flags)["restored"]
    assert target.stat().st_ino == inode and target.read_bytes() == before
    assert invoke("pull-undo", *flags, *source, **opts)["restored"]
    assert secondary.read_bytes() == before


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 2:
        sys.exit("Run python3 -I checks/vault-selection.py /absolute/path/to/devkey")
    binary = Path(sys.argv[1]).resolve(strict=True)
    assert len(ROWS) == 52
    for kind in ("1password", "bitwarden"):
        for stage in ("dev", "test_2", "prod"):
            with tempfile.TemporaryDirectory() as d:
                verify(binary, Path(d), kind, stage, expected(kind, stage))
                if kind == "1password":
                    verify_pull(binary, Path(d), stage, expected(kind, stage))
                    verify_refresh(binary, Path(d), stage, expected(kind, stage))
                if stage == "dev":
                    rows = [r for e in ("dev", "test_2", "prod", "unrelated") for r in expected(kind, e)]
                    rows.extend(dict(r, project="other", field="IGNORED") for r in expected(kind, "prod"))
                    text = f"Found {len(rows)} keys:\n\n" + "".join(
                        f'  {r["provider"]} ({r["project"]}.{r["env"]})\n    · {r["field"]}\n'
                        for r in rows)
                    verify_all(binary, Path(d), kind, rows, text.encode())
    print("Verified six reversible reference refreshes with prior mapping checks and conflict refusals.")
    print("Verified independent .dev.vars merges and undo for 156 references across three environments.")
    print("Verified 12 explicit field selections and undo without a template, covering 312 locations.")
    print("Verified 12 template merges and undo with 156 empty, 84 matching and 72 missing fields.")
    print("Verified 12 reversible merges with 312 empty, 156 matching and 156 missing fields.")
    print("Verified 12 pull destinations and 624 private 1Password references without vault access.")
    print("Verified 520 multi-project entries on both backends, including 208 out-of-scope entries.")
    print("Verified 312 scoped SecretRefs, six grouped reports, 156 selected fields and 156 cross-environment refusals.")
