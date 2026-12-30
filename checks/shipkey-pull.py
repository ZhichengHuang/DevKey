"""Differential test of new files and existing files. Run from the DevKey source root. Only use a trusted, isolated ShipKey checkout at
5f0f7d6 with dependencies installed and an independently verified Bun.
python3 -I checks/shipkey-pull.py HELPER BUN SHIPKEY_CHECKOUT
No vault clients or logins required. Only synthetic data in temporary directories.
"""
import json
import os
from pathlib import Path
import runpy
import stat
import subprocess
import sys
import tempfile


def main():
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 4:
        sys.exit(__doc__)
    helper, bun, checkout = [Path(p).resolve(strict=True) for p in sys.argv[1:]]
    checks = runpy.run_path(str(Path(__file__).with_name("shipkey-list.py")))
    subprocess.run(["git", "diff", "--no-ext-diff", "--quiet", checks["REVISION"], "--",
                    "packages", "src", "package.json", "bun.lock"], cwd=checkout, check=True)
    selection = checks["selection"]
    assert len(selection["ROWS"]) == 52
    providers = {name: dict(fields=[field]) for name, field, _, _ in selection["ROWS"]}
    config = json.dumps(dict(project="example-devkey", backend="1password",
                             vault="Demo Vault", providers=providers))

    with tempfile.TemporaryDirectory() as d:
        root = Path(d)
        checks["fixtures"](root)
        op = root / "op"
        # The stub returns a synthetic constant. We compare reference
        # locations separately using only the request arguments of the stub.
        script = op.read_text().replace('case "$1 $2" in', '''if [ "$1" = read ]; then
    printf '%s\\n' "$2" >> "$HOME/locations"
    echo SYNTHETIC
    exit 0
fi
case "$1 $2" in''')
        assert "SYNTHETIC" in script
        op.write_text(script)
        op.chmod(0o700)
        paths = root / "locations"

        def reference(code, repo, stage):
            proc = subprocess.run([bun, "--no-env-file", "--no-install", "-e", code],
                                  cwd=checkout, env=dict(PATH=d, HOME=d, REPO=str(repo), STAGE=stage),
                                  capture_output=True, timeout=90)
            assert proc.returncode == 0, "Upstream command failed on synthetic data"
            return proc.stdout

        def call(repo, args, data, success=True):
            flags = [] if data is None else ["--shipkey-list"]
            proc = subprocess.run([helper, "vault", *args, *flags], input=data or b"", cwd=repo,
                                  env={}, capture_output=True, timeout=20)
            assert proc.returncode == (0 if success else 1)
            assert not any(w in proc.stdout + proc.stderr for w in
                           [b"DEMO_", b"Demo Vault", b"op://", b"SYNTHETIC"])
            return json.loads(proc.stdout)

        pull = """
import {pullCommand} from "./src/commands/pull.ts";
await pullCommand.parseAsync(["-e", process.env.STAGE, "--no-envrc", "--no-dev-vars",
                              process.env.REPO], {from:"user"});
"""
        with_companion = pull.replace(', "--no-dev-vars"', '')
        assert with_companion != pull
        with_envrc = pull.replace('"--no-envrc", ', '')
        assert with_envrc != pull
        total = companions = exports = joint = 0
        for stage in checks["STAGES"]:
            for index, marker in enumerate((None, "wrangler.toml", "wrangler.json", "wrangler.jsonc")):
                upstream = root / f"{stage}-{index}-upstream"
                project = root / f"{stage}-{index}-devkey"
                for work in (upstream, project):
                    work.mkdir(mode=0o700)
                    (work / "shipkey.json").write_text(config)
                    if marker:
                        (work / marker).write_text("")
                before = {p.name for p in upstream.iterdir()}
                listing = reference(checks["LIST"], upstream, stage)
                paths.write_text("")
                reference(pull, upstream, stage)
                added = {p.name for p in upstream.iterdir()} - before
                assert len(added) == 1
                target = added.pop()
                plain = upstream / target
                expected = [op.replace("-dev/", f"-{stage}/") for _, _, op, _ in selection["ROWS"]]
                locations = paths.read_text().splitlines()
                assert sorted(locations) == sorted(expected)
                assert sorted(plain.read_text().splitlines()) == sorted(
                    field + "=SYNTHETIC" for _, field, _, _ in selection["ROWS"])
                assert call(project, ["pull-plan", stage], listing)["target"] == target
                create = ["pull-refs", stage, target]
                assert call(project, create, listing)["created"]
                assert call(project, ["pull-check", stage, target], listing)["checked"]
                assert not call(project, create, listing, False)["created"]
                assert {p.name for p in project.iterdir()} == before | {target}
                refs = project / target
                assert stat.S_IMODE(plain.stat().st_mode) == stat.S_IMODE(refs.stat().st_mode) == 0o600
                assert sorted(refs.read_text().splitlines()) == sorted(
                    f'{uri.rsplit("/", 1)[1]}="{uri}"' for uri in locations)
                # Fresh paired output from one reviewed list. Match all the paths
                # requested by ShipKey without invoking op in the generated file.
                paired = root / f"{stage}-{index}-set"
                paired.mkdir(mode=0o700)
                (paired / "shipkey.json").write_text(config)
                if marker:
                    (paired / marker).write_text("")
                keys = sorted(uri.rsplit("/", 1)[1] for uri in locations)
                pin = call(paired, ["pull-set-plan", stage, *keys], listing)["sha256"]
                result = call(paired, ["pull-set", stage, pin, *reversed(keys)], listing)
                assert result["primaryCreated"] and result["envrcCreated"]
                assert call(paired, ["pull-set-check", stage, pin, *keys], listing)["checked"]
                assert (paired / target).read_bytes() == refs.read_bytes()
                assert sorted((paired / ".envrc").read_text().splitlines()[1:]) == sorted(
                    f"export {uri.rsplit('/', 1)[1]}='{uri}'" for uri in locations)
                # Reproduce the same two sets of reference locations starting
                # from the old vault, and verify the independent reverse path.
                prior = paired / "shipkey.previous.json"
                prior.write_text(config.replace("Demo Vault", "Old Vault"))
                prior.chmod(0o600)
                pair = [paired / target, paired / ".envrc"]
                expected_pair = [file.read_bytes() for file in pair]
                old_pair = [data.replace(b"op://Demo Vault/", b"op://Old Vault/")
                            for data in expected_pair]
                for file, old_bytes in zip(pair, old_pair):
                    file.write_bytes(old_bytes)
                recovery = root / f"pair-{stage}-{index}"
                recovery.mkdir(mode=0o700)
                review = call(paired, ["pull-update-plan", stage, str(recovery), *keys], listing)
                update = [stage, review["sha256"], str(recovery), *reversed(keys)]
                assert call(paired, ["pull-update", *update], listing)["complete"]
                assert [file.read_bytes() for file in pair] == expected_pair
                assert call(paired, ["pull-update-status", *update, "--shipkey-list"], None)["complete"]
                assert call(paired, ["pull-update-undo", *update, "--shipkey-list"], None)["restored"]
                assert [file.read_bytes() for file in pair] == old_pair
                if not marker:
                    # Exercise upstream's full pull with an existing Worker
                    # companion in its own private, synthetic project.
                    demo = root / f"full-{stage}"
                    demo.mkdir(mode=0o700)
                    (demo / "shipkey.json").write_text(config)
                    (demo / ".dev.vars").write_bytes(b"")
                    (demo / ".dev.vars").chmod(0o600)
                    paths.write_text("")
                    reference(with_companion.replace(', "--no-envrc"', ''), demo, stage)
                    assert sorted(paths.read_text().splitlines()) == sorted(locations)
                    assert sorted((demo / target).read_text().splitlines()) == sorted((demo / ".dev.vars").read_text().splitlines())
                    assert sorted(line for line in (demo / ".envrc").read_text().splitlines() if line.startswith("export ")) == sorted(
                        f"export {uri.rsplit('/',1)[1]}=$(op read '{uri}')" for uri in locations)
                    vars_file = paired / ".dev.vars"
                    vars_file.write_bytes(old_pair[0])
                    vars_file.chmod(0o600)
                    restore = root / f"joint-{stage}"
                    restore.mkdir(mode=0o700)
                    flags = [str(restore), *keys, "--with-dev-vars"]
                    review = call(paired, ["pull-update-plan", stage, *flags], listing)
                    update = [stage,review["sha256"],*flags]
                    assert call(paired, ["pull-update", *update], listing)["complete"]
                    assert vars_file.read_bytes() == (paired / target).read_bytes() == expected_pair[0]
                    assert pair[1].read_bytes() == expected_pair[1]
                    assert call(paired, ["pull-update-undo", *update, "--shipkey-list"], None)["restored"]
                    assert vars_file.read_bytes() == old_pair[0]
                    assert [file.read_bytes() for file in pair] == old_pair
                    vars_file.unlink()
                    joint += len(locations)
                prior.unlink()
                # Select alternating entries from the actual upstream request
                # list. Only the selected paths should reach the paired output.
                subset = keys[::2]
                assert len(subset) == 26
                blank = paired / ".env.example"
                blank.write_text("".join(f"{name}=\n" for name in reversed(subset)))
                blank.chmod(0o600)
                (paired / target).unlink()
                (paired / ".envrc").unlink()
                opts = ["--template", blank.name]
                plan = call(paired, ["pull-set-plan", stage, *opts], listing)
                assert plan["templateSelected"] and plan["fields"] == len(subset)
                opts.insert(0, plan["sha256"])
                assert call(paired, ["pull-set", stage, *opts], listing)["complete"]
                assert call(paired, ["pull-set-check", stage, *opts], listing)["checked"]
                chosen = [uri for uri in locations if uri.rsplit("/", 1)[1] in subset]
                assert len(chosen) == 26
                assert sorted((paired / target).read_text().splitlines()) == sorted(
                    f'{uri.rsplit("/", 1)[1]}="{uri}"' for uri in chosen)
                assert sorted((paired / ".envrc").read_text().splitlines()[1:]) == sorted(
                    f"export {uri.rsplit('/', 1)[1]}='{uri}'" for uri in chosen)
                # Keep an existing user-owned .envrc completely out of
                # the selected primary pull and verify the same CLI locations.
                selected_output = (paired / target).read_bytes()
                (paired / target).unlink()
                local = paired / ".envrc"
                local.write_text("# user managed\n")
                original = local.stat()
                fields = [*subset, "--no-envrc"]
                plan = call(paired, ["pull-set-plan", stage, *fields], listing)
                assert plan["secondary"] is None and plan["envrcPresent"] is None
                single = [stage, plan["sha256"], *fields]
                result = call(paired, ["pull-set", *single], listing)
                assert result["primaryCreated"] and not result["envrcCreated"]
                assert call(paired, ["pull-set-check", *single], listing)["checked"]
                assert (paired / target).read_bytes() == selected_output
                assert local.read_text() == "# user managed\n" and local.stat().st_ino == original.st_ino
                assert local.stat().st_mtime_ns == original.st_mtime_ns
                # Exercise upstream's update of nonempty assignments, comparing
                # exactly the requested locations instead of materializing values.
                previous = project / "shipkey.previous.json"
                previous.write_text(config.replace("Demo Vault", "Old Vault"))
                previous.chmod(0o600)
                old = refs.read_bytes().replace(b"op://Demo Vault/", b"op://Old Vault/")
                for file in (plain, refs):
                    file.write_bytes(old)
                paths.write_text("")
                reference(pull, upstream, stage)
                requested = paths.read_text().splitlines()
                assert sorted(requested) == sorted(locations)
                assert sorted(plain.read_text().splitlines()) == sorted(f"{name}=SYNTHETIC" for name in keys)
                refresh = root / f"refresh-{stage}-{index}"
                refresh.mkdir(mode=0o700)
                flags = ["--refresh-refs", *keys]
                plan = call(project, ["pull-merge-plan", stage, target, *flags], listing)
                assert plan["refreshPositions"] == list(range(1, 53))
                base = [stage, target, str(refresh), *flags]
                assert call(project, ["pull-merge", *base, "--sha256", plan["selectionSha256"]], listing)["changed"]
                assert call(project, ["pull-merge-check", *base], None)["checked"]
                assert sorted(refs.read_text().splitlines()) == sorted(
                    f'{uri.rsplit("/", 1)[1]}="{uri}"' for uri in requested)
                assert call(project, ["pull-undo", *base], None)["restored"]
                assert refs.read_bytes() == old
                previous.unlink()
                # Readable placeholders only. Compare final assignments,
                # not byte layout or the order of appended variables.
                ordered = sorted(uri.rsplit("/", 1)[1] for uri in locations)
                initial = "# keep\nUNRELATED=local\n" + "".join(f"export {key}=\n" for key in ordered[:26])
                for file in (plain, refs):
                    file.write_text(initial)
                # Exercise the same sparse selection on an existing file.
                # Compare only selected paths against the real CLI requests.
                template = project / ".env.example"
                template.write_bytes(blank.read_bytes())
                template.chmod(0o600)
                save = root / f"scoped-{stage}-{index}"
                save.mkdir(mode=0o700)
                flags = ["--template", template.name]
                plan = call(project, ["pull-merge-plan", stage, target, *flags], listing)
                args = [stage, target, str(save), *flags]
                assert call(project, ["pull-merge", *args, plan["selectionSha256"]], listing)["changed"]
                assert call(project, ["pull-merge-check", *args], None)["checked"]
                assert refs.read_text().startswith("# keep\nUNRELATED=local\n")
                scoped = refs.read_text().splitlines()[2:]
                assert [line for line in scoped if line.endswith("=")] == [
                    f"export {name}=" for name in ordered[1:26:2]]
                assert sorted(line.removeprefix("export ") for line in scoped if not line.endswith("=")) == sorted(
                    f'{uri.rsplit("/", 1)[1]}="{uri}"' for uri in chosen)
                assert call(project, ["pull-undo", *args], None)["restored"]
                assert refs.read_text() == initial
                # The explicit selector needs no template or .envrc. The
                # order of names cannot change the review or undo binding.
                template.unlink()
                manual = root / f"manual-{stage}-{index}"
                manual.mkdir(mode=0o700)
                flags = ["--fields", *subset]
                selected = call(project, ["pull-merge-plan", stage, target, *flags], listing)
                assert selected["selectionSha256"] != plan["selectionSha256"]
                assert selected["selectedPositions"] == plan["selectedPositions"]
                base = [stage, target, str(manual)]
                write = [*base, "--fields", *reversed(subset), "--sha256", selected["selectionSha256"]]
                assert call(project, ["pull-merge", *write], listing)["changed"]
                assert call(project, ["pull-merge-check", *base, *flags], None)["checked"]
                assert refs.read_text().splitlines()[2:] == scoped
                assert call(project, ["pull-undo", *base, *flags], None)["restored"]
                assert refs.read_text() == initial
                assert not (project / ".envrc").exists()
                recovery = root / f"recovery-{stage}-{index}"
                recovery.mkdir(mode=0o700)
                paths.write_text("")
                reference(pull, upstream, stage)
                assert sorted(paths.read_text().splitlines()) == sorted(locations)
                args = [stage, target, str(recovery)]
                result = call(project, ["pull-merge", *args], listing)
                assert result["changed"] and len(result["fillPositions"]) == len(result["appendPositions"]) == 26
                assert call(project, ["pull-merge-check", *args], None)["checked"]
                managed = sorted(refs.read_text().splitlines()[2:])
                assert refs.read_text().startswith("# keep\nUNRELATED=local\n")
                assert plain.read_text().startswith("# keep\nUNRELATED=local\n")
                assert sorted(line.split("=", 1)[0] + "=SYNTHETIC" for line in managed) == sorted(
                    plain.read_text().splitlines()[2:])
                assert sorted(line.split("=", 1)[1] for line in managed) == sorted(
                    f'"{uri}"' for uri in locations)
                assert stat.S_IMODE(plain.stat().st_mode) == stat.S_IMODE(refs.stat().st_mode) == 0o600
                if not marker:
                    # ShipKey updates a pre-existing secondary .dev.vars only.
                    # Leave the primary merged so DevKey can verify its scope.
                    pair = [upstream / ".dev.vars", project / ".dev.vars"]
                    reference(with_companion, upstream, stage)
                    assert not any(file.exists() for file in pair)
                    for file in pair:
                        file.write_text(initial)
                        file.chmod(0o600)
                    paths.write_text("")
                    reference(with_companion, upstream, stage)
                    assert sorted(paths.read_text().splitlines()) == sorted(locations)
                    backup = root / f"secondary-{stage}"
                    backup.mkdir(mode=0o700)
                    flags = [stage, ".dev.vars", str(backup), "--from", target]
                    main_bytes = refs.read_bytes()
                    changed = call(project, ["pull-merge", *flags], listing)
                    assert changed["primaryChecked"] and changed["companionOf"] == target
                    assert call(project, ["pull-merge-check", *flags], None)["checked"]
                    assert pair[0].read_text().splitlines() == plain.read_text().splitlines()
                    assert pair[1].read_bytes() == main_bytes
                    assert all(stat.S_IMODE(file.stat().st_mode) == 0o600 for file in pair)
                    assert call(project, ["pull-undo", *flags], None)["restored"]
                    assert pair[1].read_text() == initial and refs.read_bytes() == main_bytes
                    companions += len(locations)
                assert call(project, ["pull-undo", *args], None)["restored"]
                assert refs.read_text() == initial
                if not marker:
                    # Compare field -> inline URI without sourcing the upstream
                    # script. ShipKey reads values. DevKey exports references.
                    reference(with_envrc, upstream, stage)
                    generated = upstream / ".envrc"
                    original = generated.read_text().splitlines()
                    assert original[0].startswith("# Auto-generated by shipkey")
                    assert sorted(line for line in original if line.startswith("export ")) == sorted(
                        f"export {uri.rsplit('/',1)[1]}=$(op read '{uri}')" for uri in locations)
                    pin = call(project, ["envrc-plan",stage,*ordered], listing)["sha256"]
                    result = call(project, ["envrc-create",stage,pin,*reversed(ordered)], listing)
                    assert result["created"] and result["referencesOnly"]
                    assert call(project, ["envrc-check",stage,*ordered], None)["sha256"] == pin
                    secondary = project / ".envrc"
                    assert secondary.read_text().splitlines()[1:] == sorted(
                        (f"export {uri.rsplit('/',1)[1]}='{uri}'" for uri in locations),
                        key=lambda line:line.split("=")[0])
                    assert stat.S_IMODE(secondary.stat().st_mode) == stat.S_IMODE(generated.stat().st_mode) == 0o600
                    for file in (secondary,generated):
                        file.write_text("# user managed\n")
                    reference(with_envrc,upstream,stage)
                    refused = subprocess.run([helper,"vault","envrc-create",stage,pin,*ordered,"--shipkey-list"],
                                             input=listing, env={}, cwd=project, capture_output=True, timeout=10)
                    assert refused.returncode == 1 and not refused.stdout
                    assert secondary.read_text() == generated.read_text() == "# user managed\n"
                    exports += len(locations)
                total += len(locations)
        assert joint == 156
        print("Compared 156 coordinated placements per file in the primary, .dev.vars and .envrc with exact undo.")
        assert total == 624 and companions == exports == 156
        print("Compared 312 named locations in primary-only pulls and existing-file merges with 12 independent restores.")
        print("Compared 12 template selections against 312 ShipKey locations in each file.")
        print("Compared 312 selected merge locations with ShipKey requests, then restored all 12 originals.")
        print("Compared 12 paired updates against 624 ShipKey locations in each file and restored both originals.")
        print("Compared 12 paired pulls against 624 ShipKey locations in both the primary file and .envrc.")
        print("Compared 156 envrc reference paths across three environments and preserved both custom files in each.")
        print("Compared three existing .dev.vars files, 156 placements and independent undo. No absent companion was created.")
        print("Compared 12 real ShipKey pull invocations with simulated op and 624 reference placements.")
        print("Compared 624 updates of nonempty references against ShipKey pull, with 12 exact restores.")
        print("Compared 12 more ShipKey pull merges and 624 placements, then restored every original.")
        print("Targets, field names and 0600 permissions agree. Synthetic literals differ from DevKey references.")


if __name__ == "__main__":
    main()
