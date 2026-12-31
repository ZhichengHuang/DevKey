"""Run the packaged sidecar with inert callbacks and private synthetic observers only."""
import errno
import json
import os
from pathlib import Path
import pty
import re
import runpy
import select
import shutil
import subprocess
import sys
import tempfile
import time

assert __debug__
here = Path(__file__).resolve().parent
project = here.parents[1] / "integrations/ui-checkpoints"


def client(root, paired):
    import fcntl
    import termios
    fcntl.ioctl(2, termios.TIOCSCTTY, 0)
    sdk = runpy.run_path(str(root/"devkey_steps.py"))
    try:
        result = sdk["run_steps"](callbacks(root), pair=paired, review=True, report=root/"report")
    except sdk["Stopped"]:
        return 2
    return 0 if result == 3 else 3


def callbacks(root, fail=False):
    def record(n):
        with (root/"effects").open("a") as log:
            print(n, file=log)
        return not fail or n != 2
    return [lambda n=i: record(n) for i in range(1, 4)]


def setup(root, program, case, pair=False):
    tool = root/"devkey-ui-steps"
    shutil.copyfile(program, tool)
    tool.chmod(0o700)
    shutil.copyfile(sdk_file, root/"devkey_steps.py")
    for side in ([root, root/"peer"] if pair else [root]):
        side.mkdir(exist_ok=True)
        helper = side/"devkey-lock-check"
        helper.write_text(f"#!{sys.executable} -I\n" + (here/"check-ui-wait.py").read_text())
        helper.chmod(0o700)
        (side/"case").write_text("step-clear" if pair and side==root else case)
    return tool


def effects(root):
    file = root/"effects"
    return file.read_text().splitlines() if file.exists() else []


def events(root, pair, count=3):
    path = root/"report"
    assert path.stat().st_mode & 0o777 == 0o600
    text = path.read_text()
    assert text.endswith("\n") and "PRIVATE" not in text
    assert not re.search(r"[A-F0-9]{16}", text)
    rows = [json.loads(line) for line in text.splitlines()]
    assert rows[0]["event"] == "started"
    confirmed = 0
    for index, row in enumerate(rows, 1):
        assert row.keys() <= {"sequence","event","step","completed","pair","total",
                              "phase","resumeAllowed","side","reason"}
        assert row["resumeAllowed"] is False and row["pair"] is pair
        assert row["total"] == count and row["sequence"] == index
        confirmed += row["event"] == "confirmed"
        assert row["completed"] == confirmed
    return rows


def plain(root, program, case, expected, pair):
    setup(root, program, case, pair)
    sdk = runpy.run_path(str(root/"devkey_steps.py"))
    try:
        assert sdk["run_steps"](callbacks(root, case=="fresh"), pair=pair, report=root/"report") == 3
        assert case == "step-clear"
    except sdk["Stopped"] as error:
        assert case != "step-clear", case
        if case in ("step-before", "step-after"):
            assert ("Second" if pair else "Local") in str(error)
            assert ("Before" if case=="step-before" else "After") in str(error)
    assert effects(root) == expected, (case, effects(root))
    last = events(root, pair)[-1]
    if case == "step-clear":
        assert last["event"] == "complete" and last["completed"] == 3
        return
    phase, step, reason = {
        "step-initial": ("initial", 0, "locked"),
        "step-before": ("before", 2, "locked"),
        "step-after": ("after", 2, "previouslyLocked"),
        "fresh": ("action", 2, None),
        "step-invalid": ("before", 1, "invalidReply"),
        "lost": ("after", 1, "coverageLost"),
        "step-eof": ("after", 1, "disconnected"),
    }[case]
    assert last["event"]=="stopped" and last["step"]==step and last["phase"]==phase, (case,last)
    assert last["completed"] == max(0,step-1)
    assert last.get("reason")==reason, (case,last)
    assert last.get("side")==(("second" if pair else "local") if reason else None)


def protocol(root, program, case):
    tool = setup(root, program, "step-clear")
    with subprocess.Popen([tool,"local","2"],stdin=subprocess.PIPE,stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE) as child:
        line = child.stdout.readline()
        assert re.fullmatch(rb"ready 1 [A-F0-9]{16}\n", line)
        if case == "extra":
            response = line.replace(b"ready", b"check")[:-1]+b" PRIVATE_CANARY\n"
        elif case=="oversize":
            response=b"x"*200
        elif case=="eof":
            response=b""
        else:
            child.stdin.write(line.replace(b"ready", b"check"))
            child.stdin.flush()
            start=child.stdout.readline()
            assert re.fullmatch(rb"begin 1 [A-F0-9]{16}\n",start)
            if case=="timeout":
                child.wait(timeout=5)
                response=b""
            elif case=="stale":
                response=line.replace(b"ready",b"ok")
            else:
                response=start.replace(b"begin 1",b"ok 2")
        out, err=child.communicate(response,timeout=5)
        assert child.returncode == 2 and not out and b"PRIVATE_CANARY" not in err,case


def report_failures(root, program):
    tool=setup(root,program,"step-clear")
    target=root/"report"
    shared=root/"shared"
    shared.mkdir()
    shared.chmod(0o755)
    existing=root/"existing"
    existing.write_text("unchanged")
    link=root/"link"
    link.symlink_to(target)
    for path in (existing,link,shared/"log"):
        result=subprocess.run([tool,"local","1","--report",path],input=b"",capture_output=True,timeout=5)
        assert result.returncode==1 and not result.stdout
    assert existing.read_text()=="unchanged" and not target.exists() and not (shared/"log").exists()
    with subprocess.Popen([tool,"local","1","--report",target],stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as child:
        ready=child.stdout.readline()
        assert ready.startswith(b"ready 1 ")
        child.stdin.write(ready.replace(b"ready",b"check"))
        child.stdin.flush()
        assert child.stdout.readline().startswith(b"begin 1 ")
        child.kill()
        child.wait(timeout=5)
    last=events(root,False,1)[-1]
    assert last["event"]=="pending" and last["step"]==1 and last["completed"]==0
    if sys.platform=="linux":
        (root/"case").write_text("fresh")
        import resource
        import signal
        def limit():
            signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
            resource.setrlimit(resource.RLIMIT_FSIZE,(cap,cap))
        cap=160
        result=subprocess.run([tool,"local","1","--report",root/"limited"],preexec_fn=limit,
                              input=b"",capture_output=True,timeout=5)
        assert result.returncode==2 and not result.stdout and (root/"limited").stat().st_size==cap
        # Cut off the confirmation after a valid action receipt. No done or ready 2.
        cap=target.stat().st_size + 16
        with subprocess.Popen([tool,"local","2","--report",root/"late"], preexec_fn=limit,
                              stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE) as child:
            ready=child.stdout.readline()
            assert ready.startswith(b"ready 1 ")
            child.stdin.write(ready.replace(b"ready",b"check"))
            child.stdin.flush()
            begin=child.stdout.readline()
            assert begin.startswith(b"begin 1 ")
            out, _=child.communicate(begin.replace(b"begin",b"ok"),timeout=5)
            assert child.returncode==2 and not out and (root/"late").stat().st_size==cap


def operator(root, program, case, pair):
    setup(root,program,"restart-"+case,pair)
    marker = root/"peer" if pair else root
    master,slave=pty.openpty()
    child=subprocess.Popen([sys.executable,"-I",__file__,"client",root,str(int(pair))],
                           start_new_session=True, stdin=subprocess.DEVNULL,stderr=slave,
                           stdout=subprocess.PIPE)
    os.close(slave)
    seen=bytearray()
    sent=None
    end=time.monotonic()+22
    try:
        while time.monotonic()<end:
            if not select.select([master],[],[],0.2)[0]:
                if child.poll() is not None:
                    break
                continue
            try:
                part=os.read(master,4096)
            except OSError as exc:
                if exc.errno==errno.EIO:
                    break
                raise
            if not part:
                break
            seen.extend(part)
            assert len(seen)<8192
            prompt=re.search(rb"(?m)^(START|DONE) 1 [A-F0-9]{16}(?=\r?\n)",seen)
            if not prompt or sent is not None:
                continue
            assert prompt[1]==(b"DONE" if case=="after" else b"START")
            assert effects(root)==(["1"] if case=="after" else [])
            sent=time.monotonic()
            if case=="while-typing":
                (marker/"relock").touch()
            else:
                answer=prompt[0] if case!="wrong" else prompt[0].replace(b"START",b"DONE")
                os.write(master,answer+b"\n")
        assert sent is not None, (case,seen[-300:])
        passed=case in ("before","after")
        assert child.wait(timeout=3)==(0 if passed else 2), (case,seen[-300:])
        assert effects(root)==(["1","2","3"] if passed else [])
        assert not child.stdout.read()
        assert (marker/"connections").read_text()=="open\n"
        rows=events(root,pair)
        paused=[row for row in rows if row["event"]=="paused"]
        assert len(paused)==1 and paused[0]["side"]==("second" if pair else "local")
        assert paused[0]["phase"]==("after" if case=="after" else "before")
        assert rows[-1]["event"]==("complete" if passed else "stopped")
        assert sum(row["event"]=="reviewed" for row in rows)==int(passed)
        if passed:
            assert time.monotonic()-sent>=5
    finally:
        os.close(master)
        if child.poll() is None:
            child.kill()
            child.wait()


def isolated_pair(root):
    # Linux-only test copy. No test switch or alternate path is compiled into the kit.
    crate = root/"ui"
    for name in ("Cargo.toml","Cargo.lock","README.md","examples/devkey-ui-steps.rs",
                 "examples/support/progress.rs"):
        (crate/name).parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(project/name,crate/name)
    shutil.copytree(project/"src",crate/"src")
    conn = Path("examples/support/connections.rs")
    source=(project/conn).read_text()
    # Keep both original pipes but substitute a second local test observer for SSH.
    source=source[:source.index("// The operator must verify")]+source[source.index("pub(super) fn connect"):]
    source=source.replace("if pair && !pair_supported()", "if !pair")
    source=source[:source.index("        let mut command")] + '''
        Some(Observer::local(&env::current_exe()?.with_file_name("peer").join("devkey-lock-check"))?)
''' + source[source.index("    } else {"):]
    assert "ssh" not in source.lower() and "Some(Observer::local" in source
    (crate/conn).write_text(source.replace(", process::Stdio","").replace("use tokio::process::Command;",""))
    target=root/"build"
    subprocess.run(["cargo","build","--locked","--offline","--manifest-path",crate/"Cargo.toml",
                    "--target-dir",target,"--example","devkey-ui-steps"],check=True)
    return target/"debug/examples/devkey-ui-steps"


if sys.argv[1]=="client":
    sys.exit(client(Path(sys.argv[2]),sys.argv[3]=="1"))
program=Path(sys.argv[1]).resolve(strict=True)
sdk_file=Path(sys.argv[2]).resolve(strict=True)
with tempfile.TemporaryDirectory() as work:
    root=Path(work).resolve()
    report_failures(root,program)
    for case in ("extra","oversize","eof","timeout","stale","wrong-step"):
        with tempfile.TemporaryDirectory(dir=root) as tmp:
            protocol(Path(tmp),program,case)
    for pair in ([False, True] if sys.platform=="linux" else [False]):
        tool=isolated_pair(root) if pair else program
        for case,expected in [("step-clear",["1","2","3"]),("step-initial",[]),
                              ("step-before",["1"]),("step-after",["1","2"]),
                              ("fresh",["1","2"]),("step-invalid",[]),("lost",["1"]),("step-eof",["1"])]:
            with tempfile.TemporaryDirectory(dir=root) as tmp:
                plain(Path(tmp),tool,case,expected,pair)
        print("Verified script boundaries, interruption and no replay for", "pair." if pair else "local.",flush=True)
        if sys.platform=="linux":
            for case in ("before","after","wrong","while-typing"):
                with tempfile.TemporaryDirectory(dir=root) as tmp:
                    operator(Path(tmp),tool,case,pair)
            print("Verified terminal review with original observers for", "pair." if pair else "local.",flush=True)
