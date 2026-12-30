"""Drive the signed Mac helper through a private terminal and a synthetic CLI."""
import errno
import hashlib
import json
import os
from pathlib import Path
import pty
import select
import sys
import tempfile
import time

fixture = Path(__file__).resolve().parents[1] / "devkey/src/scan/project/vault/bw/create/fixture.py"
user = "1194ff34-5ab1-4000-8093-c64fbbd2b359"
folder = "62b0293a-f456-475f-ac46-0b08b26c801a"
config = dict(backend="bitwarden", project="example-devkey", vault="Demo Vault",
              providers={"Example (Test)": {"fields": ["DEMO_TEST"]}})
answers = [b"READ 6c801a", b"CREATE example-devkey-dev.DEMO_TEST 6c801a",
           b"SYNTHETIC_ONLY", b"SYNTHETIC_ONLY"]


def drive(helper, home, digest, replies, success=False, recover=False, edit=None):
    action = "bw-recover" if recover else "bw-create"
    args = [str(helper), "vault", action, "dev", "DEMO_TEST", user, folder, digest]
    creating = edit in ("bw-create-fields", "bw-verify-create")
    if creating:
        args = [str(helper), "vault", edit, "dev", ".env.dev", user, folder, digest, "DEMO_TEST", "DEMO_EXTRA"]
        recover = edit == "bw-verify-create"
    elif edit:
        args[2] = edit
        args.insert(-1, "68b73687-5007-4e1f-8291-c872c2857e11")
        recover = edit in ("bw-verify-edit", "bw-verify-push")
    batch = edit in ("bw-push", "bw-verify-push")
    if batch:
        args[4] = ".env.dev"
        args.extend(["update:DEMO_TEST", "add:DEMO_EXTRA"])
    many = edit in ("bw-push-many", "bw-verify-many")
    if many:
        args = [str(helper), "vault", edit, "dev", ".env.dev", user, folder, digest]
        for i in (1, 2, 3):
            verb = "add" if i == 2 else "update"
            args.extend(["--item", f"68b73687-5007-4e1f-8291-c872c2857e1{i}", f"{verb}:KEY_{i}"])
            if i == 1:
                args.append("add:EXTRA")
    env = dict(HOME=str(home), BW_SESSION="FAKE_SESSION", PATH="/usr/bin:/bin", NODE_OPTIONS="BAD")
    pid, master = pty.fork()
    if pid == 0:
        try:
            os.chdir(home / "project")
            os.execve(helper, args, env)
        finally:
            os._exit(127)
    try:
        output = bytearray()
        cursor = 0
        deadline = time.monotonic() + 90
        while True:
            assert time.monotonic() < deadline and len(output) < 65536
            if not select.select([master], [], [], 1)[0]:
                continue
            try:
                block = os.read(master, 8192)
            except OSError as err:
                if err.errno == errno.EIO:
                    break
                raise
            if not block:
                break
            output.extend(block)
            if output.count(b"(hidden): ") > cursor:
                assert cursor < len(replies), "unexpected prompt"
                os.write(master, replies[cursor] + b"\n")
                cursor += 1
        _, status = os.waitpid(pid, 0)
        pid = None
        assert cursor == len(replies)
        assert os.WIFEXITED(status) and os.WEXITSTATUS(status) == (0 if success else 1)
        assert not any(k in output for k in [b"FAKE_SESSION", b"PRIVATE_", b"SYNTHETIC_ONLY"])
        lines = [json.loads(l) for l in output.splitlines() if l.startswith(b"{")]
        if many:
            assert len(lines) == 1
            report = lines[0]
            assert report["complete"] == success and report["verifyOnly"] == (edit == "bw-verify-many")
            assert [r["fieldCount"] for r in report["notes"]] == [2, 1, 1]
            assert [r["position"] for r in report["notes"]] == [1, 2, 3]
            assert not any(v in json.dumps(report) for v in ("KEY_", "EXTRA", user, folder, ".env.dev"))
            return report
        if success and creating:
            assert lines == [dict(backend="bitwarden", submitted=not recover, recovered=recover,
                                  receiptVerified=True, selectedFieldsVerified=2, sourceChanged=False)]
        elif success and batch:
            assert lines == [dict(backend="bitwarden", submitted=not recover,
                                  recovered=recover, selectedFieldsVerified=2,
                                  otherContentsVerified=not recover, sourceChanged=False)]
        elif success and edit:
            assert lines == [dict(backend="bitwarden", submitted=not recover,
                                  recovered=recover, targetValueVerified=True,
                                  otherContentsVerified=not recover)]
        elif success:
            assert lines == [dict(backend="bitwarden", submitted=not recover,
                                  recovered=recover, receiptVerified=True,
                                  fieldMetadataVerified=True, valueVerified=False)]
        else:
            assert not lines
    finally:
        if pid:
            os.kill(pid, 9)
            os.waitpid(pid, 0)
        os.close(master)


def check(helper, home, mode, editing=False):
    folder = home / ".local/bin"
    folder.mkdir(parents=True)
    for p in [folder, folder.parent]:
        p.chmod(0o700)
    exe = folder / "bw"
    source = fixture.parents[1] / "edit/fixture.py" if editing else fixture
    exe.write_bytes(source.read_bytes())
    exe.chmod(0o700)
    sha = hashlib.sha256(exe.read_bytes()).hexdigest()
    project = home / "project"
    project.mkdir(mode=0o700)
    settings = dict(config)
    if editing or mode.startswith("fields"):
        settings["providers"] = {"Example (Test)": {"fields": ["DEMO_TEST", "DEMO_KEEP", "DEMO_EXTRA"]}}
    (project / "shipkey.json").write_text(json.dumps(settings))
    record = folder.parent / "devkey-bw-create.pending"
    (home / "mode").write_text(mode)
    if mode.startswith("fields"):
        check_fields(helper, home, sha, mode, record)
        return
    if mode.startswith("batch"):
        check_batch(helper, home, sha, mode)
        return
    if editing:
        check_edit(helper, home, sha, mode)
        return
    if mode == "cancel":
        drive(helper, home, sha, [answers[0], b"cancel"])
    elif mode == "archived":
        drive(helper, home, sha, answers[:1])
    else:
        drive(helper, home, sha, answers, success=mode == "ok")
    if mode == "lost":
        assert record.is_file()
        drive(helper, home, sha, answers[:1])
        drive(helper, home, sha, answers[:1], success=True, recover=True)
    assert not record.exists()
    assert sorted(x.name for x in project.iterdir()) == ["shipkey.json"]
    calls = (home / "calls").read_text()
    assert calls.splitlines().count("create item") == int(mode in ("ok", "lost"))
    assert "SYNTHETIC_ONLY" not in calls


def check_edit(helper, home, sha, mode):
    record = home / ".local/devkey-bw-edit.pending"
    add = mode == "add"
    action = "bw-add-field" if add else "bw-update-field"
    verb = b"ADD" if add else b"UPDATE"
    replies = [b"READ 857e11", verb + b" example-devkey-dev.DEMO_TEST 857e11", *answers[2:]]
    drive(helper, home, sha, replies, success=mode in ("ok", "add"), edit=action)
    if mode == "lost":
        assert record.is_file()
        drive(helper, home, sha, replies[:1], edit=action)
        drive(helper, home, sha, answers[:1])
        drive(helper, home, sha, [replies[0], replies[-1]], success=True, edit="bw-verify-edit")
    assert not record.exists()
    assert sorted(x.name for x in (home / "project").iterdir()) == ["shipkey.json"]
    calls = (home / "calls").read_text()
    assert calls.splitlines().count("edit item 68b73687-5007-4e1f-8291-c872c2857e11") == int(mode != "race")
    assert "create item" not in calls and "SYNTHETIC_ONLY" not in calls and "PRIVATE_" not in calls


def check_fields(helper, home, sha, mode, record):
    source = home / "project/.env.dev"
    template = b"DEMO_EXTRA='PRIVATE_ADDED'\nIGNORE=PRIVATE_UNUSED\nDEMO_TEST=SYNTHETIC_ONLY\n"
    source.write_bytes(template)
    source.chmod(0o600)
    read = [answers[0]]
    replies = read + [b"CREATE FIELDS 2 6c801a"]
    if mode == "fields-link":
        source.rename(home / "original")
        source.symlink_to(home / "original")
        replies = read
    elif mode == "fields-conflict":
        replies = read
    elif mode == "fields-cancel":
        replies[-1] = b"cancel"
    drive(helper, home, sha, replies, success=mode == "fields", edit="bw-create-fields")
    if mode == "fields-lost":
        assert record.is_file()
        drive(helper, home, sha, read, edit="bw-create-fields")
        drive(helper, home, sha, read, recover=True)
        source.write_bytes(template.replace(b"PRIVATE_ADDED", b"PRIVATE_WRONG"))
        drive(helper, home, sha, read, edit="bw-verify-create")
        assert record.is_file()
        source.write_bytes(template)
        drive(helper, home, sha, read, success=True, edit="bw-verify-create")
    assert not record.exists() and source.read_bytes() == template
    calls = (home / "calls").read_text() if (home / "calls").exists() else ""
    assert calls.splitlines().count("create item") == int(mode in ("fields", "fields-lost"))
    assert "edit item" not in calls and "SYNTHETIC_ONLY" not in calls and "PRIVATE_" not in calls


def check_batch(helper, home, sha, mode):
    record = home / ".local/devkey-bw-edit.pending"
    source = home / "project/.env.dev"
    template = b"DEMO_TEST=SYNTHETIC_ONLY\nDEMO_EXTRA='PRIVATE_ADDED'\nIGNORED=PRIVATE_UNUSED\n"
    source.write_bytes(template)
    source.chmod(0o600)
    replies = [b"READ 857e11", b"PUSH 2 857e11"]
    if mode == "batch-cancel":
        replies[1] = b"cancel"
    if mode == "batch-link":
        source.rename(home / "original")
        source.symlink_to(home / "original")
        replies = replies[:1]
    drive(helper, home, sha, replies, success=mode == "batch", edit="bw-push")
    if mode == "batch-lost":
        assert record.is_file()
        drive(helper, home, sha, replies[:1], edit="bw-push")
        drive(helper, home, sha, replies[:1], edit="bw-verify-edit")
        source.write_bytes(template.replace(b"PRIVATE_ADDED", b"PRIVATE_OTHER"))
        drive(helper, home, sha, replies[:1], edit="bw-verify-push")
        assert record.is_file()
        source.write_bytes(template)
        drive(helper, home, sha, replies[:1], success=True, edit="bw-verify-push")
    assert not record.exists()
    assert source.read_bytes() == template
    assert sorted(x.name for x in source.parent.iterdir()) == [".env.dev", "shipkey.json"]
    if mode == "batch-link":
        assert not (home / "calls").exists()
        return
    calls = (home / "calls").read_text()
    assert calls.splitlines().count("edit item 68b73687-5007-4e1f-8291-c872c2857e11") == int(mode in ("batch", "batch-lost"))
    assert "create item" not in calls and "PRIVATE_" not in calls and "SYNTHETIC_ONLY" not in calls


def check_many(helper, home):
    folder = home / ".local/bin"
    folder.mkdir(parents=True)
    folder.chmod(0o700)
    folder.parent.chmod(0o700)
    exe = folder / "bw"
    exe.write_bytes((fixture.parents[1] / "edit/batch/many/fixture.py").read_bytes())
    exe.chmod(0o700)
    sha = hashlib.sha256(exe.read_bytes()).hexdigest()
    project = home / "project"
    project.mkdir(mode=0o700)
    providers = {f"Note {i}": dict(fields=[f"KEY_{i}"]) for i in (1, 2, 3)}
    providers["Note 1"]["fields"].append("EXTRA")
    (project / "shipkey.json").write_text(json.dumps(dict(config, providers=providers)))
    source = project / ".env.dev"
    data = b"KEY_1=PRIVATE_NEW_1\nKEY_2=PRIVATE_NEW_2\nKEY_3=PRIVATE_NEW_3\nEXTRA=PRIVATE_MORE\n"
    source.write_bytes(data)
    source.chmod(0o600)
    (home / "mode").write_text("lost")
    record = folder.parent / "devkey-bw-edit.pending"

    def review(action, answers, states, count, recovered=None):
        result = drive(helper, home, sha, answers, success=count == 3, edit=action)
        assert [r["state"] for r in result["notes"]] == states
        assert result["verifiedSubmissions"] == states.count("verified")
        assert result["recoveredPosition"] == recovered
        calls = (home / "calls").read_text().splitlines()
        assert [l[-1] for l in calls if l.startswith("edit item ")] == [str(i + 1) for i in range(count)]
        assert not any("PRIVATE_" in l for l in calls)
        assert source.read_bytes() == data

    review("bw-push-many", [answers[0], b"PUSH NOTES 3 6c801a"],
           ["verified", "unconfirmed", "not-submitted"], 2)
    assert record.is_file()
    review("bw-verify-many", answers[:1], ["matches", "matches", "different"], 2, 2)
    assert not record.exists()
    review("bw-push-many", [answers[0], b"PUSH NOTES 1 6c801a"], ["matches", "matches", "verified"], 3)
    review("bw-push-many", answers[:1], ["matches"] * 3, 3)
    assert not record.exists()


if __name__ == "__main__":
    if not __debug__ or sys.platform != "darwin" or os.geteuid() == 0 or len(sys.argv) != 2:
        sys.exit("Run on a Mac as a regular user: python3 -I checks/bw-create.py HELPER")
    for mode in ("cancel", "archived", "ok", "lost"):
        with tempfile.TemporaryDirectory() as temp:
            check(Path(sys.argv[1]).resolve(strict=True), Path(temp).resolve(), mode)
    print("Verified Bitwarden Mac hidden input, cancellation, archive conflict, create and read-only recovery.")
    for mode in ("fields", "fields-lost", "fields-cancel", "fields-conflict", "fields-link"):
        with tempfile.TemporaryDirectory() as temp:
            check(Path(sys.argv[1]).resolve(strict=True), Path(temp).resolve(), mode)
    print("Verified Bitwarden file-based creation, full value checks, cancellation and no replay.")
    for mode in ("ok", "add", "race", "lost"):
        with tempfile.TemporaryDirectory() as temp:
            check(Path(sys.argv[1]).resolve(strict=True), Path(temp).resolve(), mode, editing=True)
    print("Verified Bitwarden Mac update, append, drift rejection and read-only edit recovery.")
    for mode in ("batch", "batch-lost", "batch-cancel", "batch-link", "batch-race"):
        with tempfile.TemporaryDirectory() as temp:
            check(Path(sys.argv[1]).resolve(strict=True), Path(temp).resolve(), mode, editing=True)
    print("Verified Bitwarden Mac batch from private dotenv, cancellation, link refusal, drift and full read-only recovery.")
    with tempfile.TemporaryDirectory() as temp:
        check_many(Path(sys.argv[1]).resolve(strict=True), Path(temp).resolve())
    print("Verified Bitwarden Mac three-note push, partial progress, reconciliation and no repeat edits.")
