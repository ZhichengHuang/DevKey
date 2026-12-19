"""Exercise the production CLI under a private terminal and a synthetic bw only."""
import hashlib
import json
import os
from pathlib import Path
import pty
import select
import subprocess
import sys
import tempfile
import time

USER = "1194ff34-5ab1-4000-8093-c64fbbd2b359"
FOLDER = "62b0293a-f456-475f-ac46-0b08b26c801a"
CONFIG = dict(backend="bitwarden", project="example-devkey", vault="Demo Vault",
              providers={"Example (Test)": {"fields": ["DEMO_TEST"]}})
STATUS = dict(status="unlocked", userId=USER, serverUrl=None,
              lastSync="2026-12-10T03:10:00Z", userEmail="CANARY")
FOLDERS = [dict(id=None, name="No Folder"), dict(id=FOLDER, name="Demo Vault")]
FIELD = dict(type=1, name="example-devkey-dev.DEMO_TEST", value="CANARY")
ITEM = dict(type=2, name="Example (Test)", folderId=FOLDER, notes="CANARY",
            id="d8f16eb8-c579-4ca3-8936-a99caa633d5d", fields=[FIELD])
SCRIPT = """#!/bin/sh
set -eu
test "$PWD" = /
test "$BW_SESSION" = CANARY
test "$BW_NOINTERACTION" = true
test "$PATH" = /usr/bin:/bin
test -z "${NODE_OPTIONS-}${BITWARDENCLI_APPDATA_DIR-}${SECRET-}"
echo CANARY >&2
case "$*" in
  status) key=status ;;
  'list folders') key=folders ;;
  'list items --folderid FOLDER_ID') key=items ;;
  *) exit 2 ;;
esac
if test -f "$HOME/$key.seen"; then key=$key-again; fi
echo "$key" >> "$HOME/seen"
: > "$HOME/$key.seen"
/bin/cat "$HOME/$key.json"
if test "$key" = items && test -f "$HOME/fail"; then exit 1; fi
""".replace("FOLDER_ID", FOLDER)


def verify(helper, home, items, *, stage="dev", config=CONFIG, status=STATUS,
           folders=FOLDERS, after=None, final_folders=None, ok=True, report=True,
           count=5, cancel=False, pin=True, fail=False, link=False):
    home = home.resolve()
    project = home / "project"
    project.mkdir(mode=0o700)
    file = project / "shipkey.json"
    file.write_text(json.dumps(config))
    bin_dir = home / ".local/bin"
    bin_dir.mkdir(parents=True)
    for d in (bin_dir, bin_dir.parent):
        d.chmod(0o700)
    exe = bin_dir / "bw"
    exe.write_text(SCRIPT)
    exe.chmod(0o700)
    digest = hashlib.sha256(exe.read_bytes()).hexdigest()
    if link:
        exe.rename(bin_dir / "stub")
        exe.symlink_to("stub")
    if fail:
        (home / "fail").touch()
    for key, data in dict(status=status, folders=folders, items=items,
                          **{"folders-again": final_folders or folders,
                             "status-again": after or status}).items():
        (home / (key + ".json")).write_text(data if isinstance(data, str) else json.dumps(data))

    env = dict(HOME=str(home), PATH=str(project), BW_SESSION="CANARY",
               NODE_OPTIONS="CANARY", BITWARDENCLI_APPDATA_DIR="CANARY", SECRET="CANARY")
    argv = [helper, "vault", "bw-list", stage, USER, FOLDER, digest if pin else "b"*64]
    if ok:
        denied = subprocess.run(argv, input=b"CHECK 6c801a\n", capture_output=True,
                                env=env, cwd=project, timeout=5)
        assert denied.returncode == 1 and not denied.stdout and b"terminal" in denied.stderr
        assert not (home / "seen").exists()
    master, slave = pty.openpty()
    try:
        with subprocess.Popen(argv, stdin=slave, stdout=slave, stderr=slave,
                              cwd=project, env=env) as child:
            raw = bytearray()
            answered = False
            end = time.monotonic() + 12
            try:
                while time.monotonic() < end:
                    if select.select([master], [], [], 0.04)[0]:
                        raw.extend(os.read(master, 8192))
                        if b"to compare names." in raw and not answered:
                            assert not (home / "seen").exists()
                            os.write(master, b"NO\n" if cancel else b"CHECK 6c801a\n")
                            answered = True
                    elif child.poll() is not None:
                        break
                else:
                    raise AssertionError("terminal timed out")
            finally:
                if child.poll() is None:
                    child.kill()
            assert child.wait() == (0 if ok else 1)
    finally:
        os.close(master)
        os.close(slave)

    assert b"CANARY" not in raw and b"DEMO_" not in raw and b"Example (Test)" not in raw
    calls = (home / "seen").read_text().splitlines() if (home / "seen").exists() else []
    assert calls == ["status", "folders", "items", "folders-again", "status-again"][:count], calls
    assert list(project.iterdir()) == [file] and file.read_text() == json.dumps(config)
    reports = [json.loads(line) for line in raw.splitlines() if line.startswith(b"{")]
    assert len(reports) == int(report)
    if report:
        result = reports[0]
        assert result["userIdCompared"] and result["folderIdCompared"] and result["vaultNameCompared"]
        assert result["cliMayReturnValues"]
        assert not result["changed"] and not result["valuesVerified"] and not result["sourceVerified"]
        return result


def run(helper):
    def check(items=None, **options):
        with tempfile.TemporaryDirectory() as d:
            return verify(helper, Path(d), [ITEM] if items is None else items, **options)

    valid = check()
    assert valid["matchedFields"] == 1
    assert check([], ok=False)["missingPositions"] == [1]
    other = dict(ITEM, name="Other", id="bfb41eab-fead-474a-a73d-528683b2070a")
    assert check([other], ok=False)["wrongItemPositions"] == [1]
    assert check([ITEM, other], ok=False)["ambiguousPositions"] == [1]
    assert check([dict(ITEM, fields=[FIELD, dict(FIELD, name="example-devkey-prod.DEMO_TEST")])]) == valid

    def reject(count, **options):
        check(count=count, ok=False, report=False, **options)

    for opt in (dict(link=True), dict(pin=False), dict(cancel=True),
                dict(config=dict(CONFIG, backend="1password")), dict(stage="a-b")):
        reject(0, **opt)
    reject(1, status=dict(STATUS, userId=FOLDER))
    reject(1, status=dict(STATUS, status="locked"))
    reject(2, folders=[*FOLDERS, dict(id=USER, name="DEMO VAULT")])
    reject(2, folders=[dict(id=FOLDER, name="Elsewhere")])
    reject(3, fail=True)
    reject(3, items='[{"name":"CANARY","name":"wrong"}]')
    reject(3, items="CANARY")
    reject(3, items=[dict(ITEM, fields=[[FIELD["name"], 1]])])
    reject(3, items=[dict(ITEM, fields=[dict(FIELD, name="example-devkey-dev.BAD.NAME")])])
    reject(3, items=[ITEM, dict(other, name=ITEM["name"].upper())])
    for delta in (dict(folderId=USER), dict(type=1), dict(organizationId=USER),
                  dict(deletedDate="deleted"), dict(fields=[FIELD, FIELD]),
                  dict(fields=[dict(FIELD, type=0)])):
        reject(3, items=[dict(ITEM, **delta)])
    reject(4, final_folders=[dict(id=USER, name="Demo Vault")])
    for delta in (dict(userId=FOLDER), dict(serverUrl="https://wrong.example"),
                  dict(lastSync="later"), dict(status="locked")):
        reject(5, after=dict(STATUS, **delta))
    print("Verified Bitwarden CLI inventory, placement, isolation and changed user/folder refusal.")


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 2:
        sys.exit("Run as a regular user: python3 -I checks/bw-list.py HELPER")
    run(Path(sys.argv[1]).resolve(strict=True))
