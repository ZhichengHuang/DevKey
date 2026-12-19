"""Exercise only local history reads, using synthetic v1/v2/v5 journals in a private directory."""
import hashlib
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import time
import uuid

assert __debug__ and os.getuid() != 0
helper = Path(sys.argv[1]).resolve(strict=True)


def create(root, archived, single=False):
    run = str(uuid.uuid4())
    targets = [dict(kind="github", action="create", state="1" * 64),
               dict(kind="cloudflare", action="replace", state="2" * 64)]
    if single:
        targets = targets[:1]
    if archived:
        for t in targets:
            t["receipt"] = "3" * 64
    journal = dict(run=run, binding="4" * 64, source="5" * 64, targets=targets,
                   completed=len(targets) if archived else 0, pending=not archived)
    digest = hashlib.sha256(json.dumps(journal, separators=(",", ":")).encode()).hexdigest()
    data = dict(version=5 if single else (2 if archived else 1), checksum=digest, journal=journal)
    path = root / (f".devkey-sync-{run}.json" if archived else ".devkey-sync.json")
    path.write_text(json.dumps(data))
    path.chmod(0o600)
    return run


def check(root, success, expect_report=True):
    before = {p.name: p.read_bytes() for p in root.iterdir()}
    master, tty = os.openpty()
    try:
        args = [helper, "vault", "sync-run", "history"]
        # Drain as the helper runs. The macOS PTY can fill before a
        # multi-run report is written, blocking the child before it exits.
        os.set_blocking(master, False)
        data = bytearray()
        with subprocess.Popen(args, cwd=root, stdin=tty, stdout=tty, stderr=tty,
                              env=dict(HOME=str(root), PATH=str(root))) as result:
            deadline = time.monotonic() + 10
            try:
                while True:
                    if time.monotonic() >= deadline:
                        raise TimeoutError("sync history terminal check timed out")
                    done = result.poll() is not None
                    if not select.select([master], [], [], 0.05)[0]:
                        if done:
                            break
                        continue
                    try:
                        chunk = os.read(master, 16384)
                    except BlockingIOError:
                        continue
                    assert chunk and len(data) + len(chunk) <= 256 * 1024
                    data.extend(chunk)
            finally:
                if result.poll() is None:
                    result.kill()
    finally:
        os.close(tty)
        os.close(master)
    assert before == {p.name: p.read_bytes() for p in root.iterdir()}
    assert (result.returncode == 0) == success
    assert not any(str(i).encode() * 64 in data for i in range(1, 6))
    reports = [json.loads(line) for line in data.splitlines() if line.startswith(b"{")]
    assert len(reports) == int(expect_report)
    if not expect_report:
        return
    report, = reports
    assert report["attentionRequired"] == (not success)
    for key in ("remoteChecked", "submitted", "valuesRead", "valuesVerified"):
        assert report[key] is False
    assert all(row["next"] is None for row in report["runs"])
    return report


with tempfile.TemporaryDirectory() as temp:
    project = Path(temp)
    if sys.platform == "darwin":
        assert check(project, False)["total"] == 0
        archived = create(project, True)
        completed = check(project, True)
        assert completed["runs"][0]["run"] == archived and completed["completed"] == 1
        assert completed["runs"][0]["recordedReceipts"] == 2
        current = create(project, False)
        report = check(project, False)
        assert report["activeRun"] == current and report["uncertain"] == 1
        assert [row["run"] for row in report["runs"]] == [current, archived]
        one = create(project, True, single=True)
        report = check(project, False)
        assert report["completed"] == 2 and report["uncertain"] == 1
        row, = [row for row in report["runs"] if row["run"] == one]
        assert row["recordedReceipts"] == len(row["targets"]) == 1
        assert row["targets"][0]["state"] == "metadata-confirmed"
        path = project / f".devkey-sync-{one}.json"
        valid = path.read_text()
        old = json.loads(valid)
        old["version"] = 2
        path.write_text(json.dumps(old))
        check(project, False, False)
        path.write_text(valid)
        (project / f".devkey-sync-{archived}.json").chmod(0o644)
        check(project, False, False)
        print("Verified single-target v5 history alongside v1/v2 and refused a downgraded record.")
        print("Verified sync history across archived and uncertain runs, redaction and unsafe files.")
    else:
        check(project, False, False)
        print("Verified sync history is unavailable outside macOS.")
