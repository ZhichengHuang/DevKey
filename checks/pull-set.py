"""Run the reference-only single and multi-file pull against synthetic inventories."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import stat
import subprocess
import sys
import tempfile


def main():
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 2:
        sys.exit("Run python3 -I checks/pull-set.py /absolute/path/to/devkey as a regular user")
    helper = Path(sys.argv[1]).resolve(strict=True)
    fixtures = runpy.run_path(str(Path(__file__).with_name("vault-selection.py")))
    rows = fixtures["ROWS"]
    assert len(rows) == 52
    names = sorted(field for _, field, _, _ in rows)
    fields = names[::2]
    config = dict(project="example-devkey", backend="1password", vault="Demo Vault",
                  providers={name: dict(fields=[field]) for name, field, _, _ in rows})
    for env in ("dev", "test_2", "prod"):
        refs = {key: uri.replace("-dev/", f"-{env}/") for _, key, uri, _ in rows}
        inventory = fixtures["expected"]("1password", env)
        listing = json.dumps(inventory).encode()
        for marker in (None, "wrangler.toml", "wrangler.jsonc", "wrangler.json"):
            with tempfile.TemporaryDirectory() as work:
                root = Path(work)
                cfg = root / "shipkey.json"
                cfg.write_text(json.dumps(config))
                cfg.chmod(0o600)
                if marker:
                    (root / marker).write_bytes(b"")
                suffix = {"dev": "development", "prod": "production"}.get(env, env)
                name = ((".dev.vars" if env == "dev" else f".dev.vars.{suffix}")
                        if marker else f".env.{suffix}.local")
                primary, rc = root / name, root / ".envrc"
                if not marker:
                    (root / ".dev.vars").write_text("LEAVE=CANARY\n")

                def call(action, *args, data=listing, code=0):
                    p = subprocess.run([helper, "vault", action, env, *args], input=data,
                                       cwd=root, env={}, capture_output=True, timeout=10)
                    assert p.returncode == code, (action, name, code, p.returncode)
                    assert not any(x in p.stdout + p.stderr for x in
                                   (b"DEMO_", b"op://", b"Demo Vault", b"example-devkey", b"CANARY"))
                    if code and not p.stdout:
                        return None
                    reply = json.loads(p.stdout)
                    assert reply["target"] == name
                    if "--with-dev-vars" in args:
                        assert reply["secondary"] == ".dev.vars"
                        assert reply["tertiary"] == (None if "--no-envrc" in args else ".envrc")
                    elif "--no-envrc" in args:
                        assert reply["secondary"] is None and reply["envrcPresent"] is None
                        assert not reply["envrcCreated"]
                    else:
                        assert reply["secondary"] == ".envrc"
                    assert reply["referencesOnly"]
                    assert reply["inventoryChecked"] == (action not in ("pull-update-status", "pull-update-undo"))
                    assert not any(reply[k] for k in ("direnvInvoked", "vaultAccessed", "valuesVerified"))
                    return reply

                before = set(root.iterdir())
                plan = call("pull-set-plan", *fields)
                assert not plan["complete"] and plan["fields"] == 26 and not plan["templateSelected"]
                assert set(root.iterdir()) == before
                pin = plan["sha256"]
                # Compute the plan independently, including the unselected
                # mappings, even though those must never appear in either file.
                def render(keys):
                    return "".join(f'{k}="{refs[k]}"\n' for k in keys).encode()

                script = ("# DevKey references only. Review before direnv allow.\n" +
                          "".join(f"export {k}='{refs[k]}'\n" for k in fields)).encode()
                digest = hashlib.sha256(b"devkey.pull-set.v1\0")
                for part in (env.encode(), b"\0", render(names), name.encode(),
                             render(fields), b".envrc", script):
                    digest.update(len(part).to_bytes(8, "big"))
                    digest.update(part)
                assert digest.hexdigest() == pin
                assert not call("pull-set-check", pin, *fields, code=1)["complete"]
                assert call("pull-set", "0"*64, *fields, code=1) is None
                assert call("pull-set", pin, *names, code=1) is None
                assert call("pull-set", pin, *fields, "--shipkey-list", code=1) is None
                assert call("pull-set-plan", code=1) is None
                assert call("pull-set-plan", *fields, fields[0], code=1) is None
                assert call("pull-set-plan", "NOT_CONFIGURED", code=1) is None
                for bad in [inventory[:-1], [*inventory, inventory[0]],
                            [*inventory, dict(inventory[0], field="EXTRA")],
                            [dict(inventory[0], value="CANARY"), *inventory[1:]]]:
                    assert call("pull-set", pin, *fields, data=json.dumps(bad).encode(), code=1) is None
                # Change one mapping outside the selected set. The two expected
                # files stay the same, but the original review no longer applies.
                changed = json.loads(cfg.read_bytes())
                for spec in changed["providers"].values():
                    if spec["fields"] == [names[1]]:
                        spec["fields"] = ["DEMO_ALTERNATE"]
                changed_list = [dict(item, field="DEMO_ALTERNATE") if item["field"] == names[1]
                                else item for item in inventory]
                cfg.write_text(json.dumps(changed))
                changed_data = json.dumps(changed_list).encode()
                assert call("pull-set-plan", *fields, data=changed_data)["sha256"] != pin
                assert call("pull-set", pin, *fields, data=changed_data, code=1) is None
                cfg.write_text(json.dumps(config))
                assert set(root.iterdir()) == before
                if not marker:
                    (root / "wrangler.toml").write_text("")
                    assert not call("pull-set", pin, *fields, code=1)
                    (root / "wrangler.toml").unlink()
                for file in (rc, primary):
                    file.symlink_to("missing")
                    assert call("pull-set", pin, *fields, code=1) is None
                    assert file.is_symlink() and set(root.iterdir()) == before | {file}
                    file.unlink()
                    file.write_bytes(b"# CANARY\n")
                    file.chmod(0o600)
                    assert call("pull-set", pin, *fields, code=1) is None
                    assert file.read_bytes() == b"# CANARY\n" and set(root.iterdir()) == before | {file}
                    file.unlink()
                made = call("pull-set", pin, *reversed(fields))
                assert made["primaryCreated"] and made["envrcCreated"] and made["complete"]
                assert primary.read_bytes() == render(fields) and rc.read_bytes() == script
                assert call("pull-set-check", pin, *fields)["checked"]
                assert set(root.iterdir()) == before | {primary, rc}
                if not marker:
                    assert (root / ".dev.vars").read_text() == "LEAVE=CANARY\n"

                def identity(file):
                    info = file.stat()
                    assert stat.S_IMODE(info.st_mode) == 0o600 and info.st_nlink == 1
                    return info.st_ino, info.st_mtime_ns, hashlib.sha256(file.read_bytes()).digest()

                for missing, kept in ((rc, primary), (primary, rc)):
                    original, unchanged = identity(missing), identity(kept)
                    again = call("pull-set", pin, *fields)
                    assert again["complete"] and not again["primaryCreated"] and not again["envrcCreated"]
                    assert original == identity(missing) and unchanged == identity(kept)
                    missing.unlink()
                    assert not call("pull-set-check", pin, *fields, code=1)["checked"]
                    kept.chmod(0o640)
                    assert call("pull-set", pin, *fields, code=1) is None and not missing.exists()
                    kept.chmod(0o600)
                    link = root / "extra"
                    os.link(kept, link)
                    assert call("pull-set", pin, *fields, code=1) is None and not missing.exists()
                    link.unlink()
                    fixed = call("pull-set", pin, *fields)
                    assert fixed["primaryCreated"] == (missing == primary)
                    assert fixed["envrcCreated"] == (missing == rc)
                    assert identity(kept) == unchanged and identity(missing)[2] == original[2]
                    assert call("pull-set-check", pin, *fields)["checked"]

                # Use the same selection from a reviewed, empty dotenv template.
                # Pin the filename separately from the rendered files and mode.
                template = root / f".env.{suffix}.example"
                other = root / ".dev.vars.template"
                opts = ("--template", template.name)
                blank = "".join(f"{key}=\n" for key in fields)
                template.write_text(blank)
                template.chmod(0o600)
                other.write_text(blank)
                other.chmod(0o600)
                primary.unlink()
                rc.unlink()
                chosen = call("pull-set-plan", *opts)
                assert chosen["templateSelected"] and chosen["fields"] == 26
                for part in (b"--template", template.name.encode()):
                    digest.update(len(part).to_bytes(8, "big"))
                    digest.update(part)
                review = chosen["sha256"]
                assert digest.hexdigest() == review and review != pin
                for args in [fields, ("--template", other.name), (*opts, fields[0]),
                             ("--template",), ("--template", "./" + template.name)]:
                    assert call("pull-set", review, *args, code=1) is None
                assert call("pull-set", pin, *opts, code=1) is None
                wrong = root / ".env.other.example"
                wrong.write_text(blank)
                assert call("pull-set-plan", "--template", wrong.name, code=1) is None
                for bad in ("", "# CANARY\n", "UNKNOWN_NAME=\n", blank + fields[0] + "=\n",
                            fields[0] + "=CANARY\n", blank + "echo CANARY\n"):
                    template.write_text(bad)
                    assert call("pull-set-plan", *opts, code=1) is None
                template.write_text(blank)
                template.chmod(0o620)
                assert call("pull-set", review, *opts, code=1) is None
                template.unlink()
                template.symlink_to(other.name)
                assert call("pull-set", review, *opts, code=1) is None
                template.unlink()
                os.link(other, template)
                assert call("pull-set", review, *opts, code=1) is None
                template.unlink()
                assert not primary.exists() and not rc.exists()
                template.write_text("# CANARY\n" + "".join(
                    f'export {key}=""\n' for key in reversed(fields)))
                template.chmod(0o600)
                assert call("pull-set-plan", *opts)["sha256"] == review
                made = call("pull-set", review, *opts)
                assert made["primaryCreated"] and made["envrcCreated"] and made["complete"]
                assert primary.read_bytes() == render(fields) and rc.read_bytes() == script
                assert call("pull-set-check", review, *opts)["checked"]
                # Rotate a generated pair to a different vault. No real
                # secrets, external commands, shell evaluation or direnv.
                prior = root / "shipkey.previous.json"
                prior.write_text(json.dumps({**config, "vault": "Old Vault"}))
                prior.chmod(0o600)
                old = [file.read_bytes().replace(b"op://Demo Vault/", b"op://Old Vault/")
                       for file in (primary, rc)]
                for file, content in zip((primary, rc), old):
                    file.write_bytes(content)
                original = [identity(f) for f in (primary, rc)]
                # Only an explicit existing companion outside Wrangler projects.
                companion = root / ".dev.vars"
                extra = (*opts, "--with-dev-vars")
                with tempfile.TemporaryDirectory() as private:
                    assert call("pull-update-plan", private, *extra, code=1) is None
                    assert not list(Path(private).iterdir())
                if not marker:
                    kept = root / "custom"
                    companion.rename(kept)
                    companion.write_bytes(old[0])
                    companion.chmod(0o600)
                    for include_script in (True, False):
                        flags = extra if include_script else (*extra, "--no-envrc")
                        with tempfile.TemporaryDirectory() as private:
                            proposal = call("pull-update-plan", private, *flags)
                            args = (proposal["sha256"], private, *flags)
                            # No writes after drift, including unrelated text.
                            companion.write_bytes(old[0] + b"LEAVE=CANARY\n")
                            assert call("pull-update", *args, code=1) is None
                            assert not list(Path(private).iterdir())
                            assert [identity(f) for f in (primary, rc)] == original
                            companion.write_bytes(old[0])
                            saved = identity(companion)
                            assert call("pull-update", *args)["complete"]
                            assert primary.read_bytes() == companion.read_bytes() == render(fields)
                            assert rc.read_bytes() == (script if include_script else old[1])
                            assert call("pull-update-status", *args, data=b"")["phase"] == "updated"
                            assert call("pull-update-undo", *args, data=b"")["restored"]
                            assert identity(companion) == saved
                            assert [identity(f) for f in (primary, rc)] == original
                    kept.replace(companion)
                with tempfile.TemporaryDirectory() as private:
                    recovery = Path(private)
                    proposed = call("pull-update-plan", private, *opts)
                    assert proposed["phase"] == "original" and proposed["templateSelected"]
                    assert proposed["vaultNameCompared"]
                    assert proposed["refreshPositions"] == proposed["selectedPositions"] == list(range(1, 53, 2))
                    assert not proposed["changed"] and not list(recovery.iterdir())
                    update_pin = proposed["sha256"]
                    assert update_pin != review
                    args = (update_pin, private, *opts)
                    for different in (fields, ("--template", other.name), (*opts, "--shipkey-list")):
                        assert call("pull-update", update_pin, private, *different, code=1) is None
                    template.write_text(blank.replace(fields[0], names[1], 1))
                    assert call("pull-update", *args, code=1) is None
                    template.write_text(blank)
                    prior.write_text(json.dumps({**config, "vault": "Wrong Vault"}))
                    assert call("pull-update", *args, code=1) is None
                    prior.write_text(json.dumps({**config, "vault": "Old Vault"}))
                    assert call("pull-update", *args, data=b"[]", code=1) is None
                    assert not list(recovery.iterdir())
                    assert call("pull-update", *args)["complete"]
                    assert primary.read_bytes() == render(fields) and rc.read_bytes() == script
                    assert call("pull-update-status", *args, data=b"")["phase"] == "updated"
                    assert call("pull-set-check", review, *opts)["checked"]
                    assert sorted(file.name for file in recovery.iterdir()) == [
                        "DevKey.check", "DevKey.envrc", "DevKey.primary"]
                    for file in recovery.iterdir():
                        identity(file)
                    assert call("pull-update-undo", *args, data=b"")["restored"]
                    assert [identity(f) for f in (primary, rc)] == original
                    assert call("pull-update-status", *args, data=b"")["phase"] == "prepared"
                    assert call("pull-update", *args)["complete"]
                prior.unlink()
                kept_id = identity(primary)
                rc.unlink()
                template.write_text(blank.replace(fields[0], names[1], 1))
                assert call("pull-set", review, *opts, code=1) is None
                assert not rc.exists() and identity(primary) == kept_id
                template.write_text(blank)
                grouped = f"Found {len(inventory)} keys:\n\n" + "".join(
                    f'  {r["provider"]} (example-devkey.{env})\n    · {r["field"]}\n'
                    for r in inventory)
                cli = (*opts, "--shipkey-list")
                data = grouped.encode()
                assert call("pull-set", review, *cli, data=data, code=1) is None
                assert not rc.exists()
                text_plan = call("pull-set-plan", *cli, data=data)
                assert not text_plan["vaultNameCompared"] and text_plan["sha256"] != review
                done = call("pull-set", text_plan["sha256"], *cli, data=data)
                assert done["envrcCreated"] and not done["primaryCreated"]
                assert call("pull-set-check", text_plan["sha256"], *cli, data=data)["checked"]
                assert rc.read_bytes() == script and identity(primary) == kept_id
                assert template.read_text() == other.read_text() == blank
                # A project with its own .envrc must not even require that
                # file to be readable. Single-file plans cannot create it.
                rc.unlink()
                primary.unlink()
                single = (*fields, "--no-envrc")
                single_plan = call("pull-set-plan", *single)
                one = single_plan["sha256"]
                assert not single_plan["complete"] and one not in (pin, review)
                expected = hashlib.sha256(b"devkey.pull-set.primary.v1\0")
                for part in (env.encode(), b"\0", render(names), name.encode(), render(fields)):
                    expected.update(len(part).to_bytes(8, "big"))
                    expected.update(part)
                assert expected.hexdigest() == one
                assert not call("pull-set-check", one, *single, code=1)["complete"]
                assert call("pull-set", pin, *single, code=1) is None
                assert call("pull-set", one, *fields, code=1) is None
                assert call("pull-set", one, *names, "--no-envrc", code=1) is None
                assert call("pull-set-plan", "--no-envrc", code=1) is None
                assert call("pull-set-plan", *single, "--no-envrc", code=1) is None
                assert call("pull-set", one, *single, data=json.dumps(inventory[:-1]).encode(), code=1) is None
                assert not primary.exists() and not rc.exists()
                rc.symlink_to("absent")
                assert call("pull-set-plan", *single)["sha256"] == one
                assert call("pull-set", one, *single)["primaryCreated"]
                assert call("pull-set-check", one, *single)["checked"]
                assert primary.read_bytes() == render(fields) and rc.is_symlink()
                assert os.readlink(rc) == "absent" and not (root / "absent").exists()
                rc.unlink()
                rc.write_text("echo CANARY\n")
                rc.chmod(0o600)
                preserved = identity(rc)
                same = identity(primary)
                assert not call("pull-set", one, *single)["primaryCreated"]
                assert call("pull-set", pin, *fields, code=1) is None
                assert identity(primary) == same
                primary.unlink()
                single_template = (*opts, "--no-envrc", "--shipkey-list")
                single_cli = call("pull-set-plan", *single_template, data=data)
                assert single_cli["templateSelected"] and not single_cli["vaultNameCompared"]
                token = single_cli["sha256"]
                assert token not in (one, review, text_plan["sha256"])
                assert call("pull-set", token, *opts, "--no-envrc", code=1) is None
                assert call("pull-set", token, *single_template, data=data)["primaryCreated"]
                assert call("pull-set-check", token, *single_template, data=data)["checked"]
                assert primary.read_bytes() == render(fields) and identity(rc) == preserved
                primary.write_bytes(b"CANARY=local\n")
                assert call("pull-set", token, *single_template, data=data, code=1) is None
                assert primary.read_bytes() == b"CANARY=local\n" and identity(rc) == preserved
                if not marker:
                    assert (root / ".dev.vars").read_text() == "LEAVE=CANARY\n"
    print("Verified six companion updates across three environments, with optional .envrc and exact undo.")
    print("Verified 12 paired template updates, 312 references per file and exact reversal before reapplying.")
    print("Verified 12 primary-only pulls with 312 selected references and untouched custom or linked .envrc files.")
    print("Verified 12 blank template plans with JSON and ShipKey lists, including changed selections and partial resumes.")
    print("Verified 12 two-file pull plans, 312 selected references per file and 24 partial resumes.")


if __name__ == "__main__":
    main()
