"""Run the foreground archive tool against synthetic Apple tools on Linux."""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
TOOL = "devkey-xcode-archive"
FAKE = r'''
from pathlib import Path
import hashlib, os, plistlib, sys, time
exe, *args = sys.argv
exe = Path(exe).name
base = Path(os.environ["HOME"])
case = base.name
mac = not case.endswith("iphone")
leaf = b"public test bytes"
bundle = "dev.example.test"
assert not any(k.startswith("DEVKEY_") for k in os.environ)
assert not sys.stdin.buffer.read(1)
def record(step):
    with (base / "events").open("a") as f:
        print(step,file=f)
if exe == "security":
    assert args == ["find-identity","-v","-p","codesigning",str(base/"fixture.keychain-db")]
    record("query")
    if case == "default-query":
        (base / "other").touch()
    if case == "missing":
        sys.exit(0)
    print('1) ' + hashlib.sha1(leaf).hexdigest() + ' "Apple Development: PRIVATE_ARCHIVE_TEST"')
    sys.exit(0)
assert "XCODE_XCCONFIG_FILE" not in os.environ and "TOKEN_CANARY" not in os.environ
assert os.environ["GIT_TERMINAL_PROMPT"] == "0"
print("PRIVATE_ARCHIVE_TEST")
if exe=="xcodebuild":
    dest = "generic/platform=" + ("macOS" if mac else "iOS")
    root = base/"src"
    proj = "Fixture App." + ("xcodeproj" if mac else "xcworkspace")
    archive = Path(args[-2])
    assert Path.cwd()==root and archive.parent.parent==base
    assert args == ["-project" if mac else "-workspace",str(root/proj),"-scheme","Fixture App",
        "-configuration","Release","-destination",dest,"-derivedDataPath",str(archive.parent/"DerivedData"),
        "-disableAutomaticPackageResolution","-skipPackageUpdates","-archivePath",str(archive),"archive"]
    record("archive")
    if case == "default-build":
        (base / "other").touch()
    if case in ("relock","file-relock","switch"):
        (base/case).touch()
        time.sleep(3)
    if case=="compile":
        sys.exit(1)
    if case=="collision":
        (base/"Final.xcarchive").write_bytes(b"original")
    app=archive/"Products/Applications/Fixture App.app"
    metadata=app/"Contents" if mac else app
    metadata.mkdir(parents=True)
    (archive/"Info.plist").write_bytes(plistlib.dumps({"ApplicationProperties":{
        "ApplicationPath":"Applications/Fixture App.app" if case!="wrong-path" else "../outside",
        "CFBundleIdentifier":bundle}},fmt=plistlib.FMT_BINARY))
    (metadata/"Info.plist").write_bytes(plistlib.dumps({"CFBundleIdentifier":bundle if case!="wrong-id" else "dev.other",
        "CFBundlePackageType":"APPL","DTPlatformName":"macosx" if mac and case!="platform" else "iphoneos"}))
    if case=="link":
        app.rename(base/"outside.app")
        app.symlink_to(base/"outside.app")
else:
    assert exe=="codesign"
    assert args[-1].endswith("/Build.xcarchive/Products/Applications/Fixture App.app")
    if args[:-1]==["--verify","--strict","--deep"]:
        record("verify")
        if case=="verify":
            sys.exit(1)
    else:
        assert args[:-1]==["--display","--extract-certificates"]
        record("extract")
        if case == "default-publish":
            (base / "other").touch()
        if case=="late":
            (base/"relock").touch()
        Path("codesign0").write_bytes(leaf if case!="wrong-leaf" else b"unknown")
'''


def build(temp):
    src = temp / "xtask"
    for name in ("Cargo.toml", "Cargo.lock", "src/signing.rs", "src/prebuild/staging.rs",
                 "examples/devkey-xcode-archive.rs", "examples/support/archive.rs",
                 "examples/support/xcode.rs"):
        file = src / name
        file.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / "xtask" / name, file)
    shutil.copytree(ROOT/"xtask/src/signing", src/"src/signing")
    (temp/"devkey/src").mkdir(parents=True)
    shutil.copyfile(ROOT/"devkey/src/clock.rs", temp/"devkey/src/clock.rs")
    (temp/"devkey/console.rs").write_text(r"""
pub(crate) fn current(_: u32) -> Option<(u32,bool)> {
    let base=std::env::current_dir().ok()?;
    if base.ends_with("absent") {return None;}
    Some((if base.join("switch").exists(){502}else{501},
        base.join("relock").exists() || !base.join("desktop").exists()))
}
""")
    # A default can change without touching either file. Simulate the
    # system resolver only in this isolated copy, never in the shipped tool.
    (src/"src/signing/default_file.rs").write_text(r"""
impl super::Keychain {
    pub(crate) fn current_default() -> Option<Self> {
        let base = std::env::current_dir().ok()?;
        std::fs::write(base.join("default-read"), []).ok()?;
        if base.ends_with("default-none") { return None; }
        let path = if base.ends_with("default-project") { base.join("src/project.keychain-db") }
            else if base.join("other").exists() { base.join("other.keychain-db") }
            else { base.join("fixture.keychain-db") };
        Self::resolve(None, Some(&path)).ok()
    }
}
""")
    (src/"src/signing/status.rs").write_text(r"""
pub(super) fn unlocked(file: &super::File) -> Option<bool> {
    let base=file.path.parent()?;
    std::fs::write(base.join("sample"), []).ok()?;
    Some(base.join("ready").exists() && !base.join("file-relock").exists())
}
""")
    for name in ("security", "codesign", "xcodebuild"):
        tool = temp / name
        tool.write_text("#!" + sys.executable + " -I\n" + FAKE)
        tool.chmod(0o700)
    for name in ("src/signing.rs", "examples/devkey-xcode-archive.rs", "examples/support/archive.rs",
                 "examples/support/xcode.rs"):
        path = src / name
        text = path.read_text()
        for exe in ("security", "codesign", "xcodebuild"):
            text = text.replace(f'"/usr/bin/{exe}"', json.dumps(str(temp / exe)))
        if name == "examples/devkey-xcode-archive.rs":
            gate = 'cfg!(all(target_os = "macos", target_arch = "aarch64"))'
            assert text.count(gate) == 1
            text = text.replace(gate, "true")
        path.write_text(text)
    target = temp / "target"
    subprocess.run(["cargo","build","--locked","--offline","--example",TOOL,
                    "--target-dir",target],cwd=src,check=True)
    return target / "debug/examples" / TOOL


def check(base, program):
    case = base.name
    mac = not case.endswith("iphone")
    project = base/"src"/("Fixture App.xcodeproj" if mac else "Fixture App.xcworkspace")
    project.mkdir(parents=True,mode=0o700)
    base.chmod(0o700)
    marker = project/("project.pbxproj" if mac else "contents.xcworkspacedata")
    marker.write_text("original")
    chain = base/"fixture.keychain-db"
    chain.touch(mode=0o600)
    output = base/"Final.xcarchive"
    env = {**os.environ,"HOME":str(base),"DEVKEY_SIGNING_KEYCHAIN":str(chain),
           "TOKEN_CANARY":"PRIVATE_ARCHIVE_TEST","XCODE_XCCONFIG_FILE":"/nonexistent",
           "DEVKEY_MAC_IDENTITY" if mac else "DEVKEY_IOS_IDENTITY":"Apple Development: PRIVATE_ARCHIVE_TEST"}
    default = case.startswith("default-")
    if default:
        (base/"other.keychain-db").touch(mode=0o600)
        (base/"src/project.keychain-db").touch(mode=0o600)
    if case == "default-empty":
        env["DEVKEY_SIGNING_KEYCHAIN"] = ""
    if case == "unset" or (default and case not in ("default-conflict","default-empty")):
        env.pop("DEVKEY_SIGNING_KEYCHAIN")
    if case not in ("mac","default-mac"):
        (base/"desktop").touch()
    if mac:
        (base/"ready").touch()
    args = [program,"mac" if mac else "iphone",project,"Fixture App","dev.example.test",output,"--wait-default-desktop" if default else "--wait-desktop"]
    events=base/"events"
    with subprocess.Popen(args,env=env,cwd=base,stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE,stderr=subprocess.PIPE) as proc:
        try:
            if case in ("mac","iphone","changed","replace","default-mac","default-iphone","default-swap","default-wait"):
                deadline = time.monotonic()+6
                while not (base/"sample").exists() and proc.poll() is None and time.monotonic()<deadline:
                    time.sleep(0.03)
                assert (base/"sample").exists(),case
                if case in ("mac","iphone","default-mac","default-iphone"):
                    time.sleep(2.3)
                    assert proc.poll() is None and not events.exists(),case
                    (base/("desktop" if mac else "ready")).touch()
                elif case=="default-wait":
                    (base/"other").touch()
                elif case=="changed":
                    marker.write_text("modified")
                else:
                    chain.rename(base/"old")
                    chain.touch(mode=0o600)
            out, err = proc.communicate(timeout=14)
        finally:
            if proc.poll() is None:
                proc.kill()
    success = case in ("mac","iphone","default-mac","default-iphone")
    assert (base/"default-read").exists() == (default and case not in ("default-conflict","default-empty")), case
    assert proc.returncode==(0 if success else 2), (case,err[-320:])
    assert bool(out)==success and b"PRIVATE_ARCHIVE_TEST" not in out+err and bytes(base) not in out+err,case
    assert output.is_dir()==success and not list(base.glob("devkey-prebuild-*")),case
    if success:
        assert output.stat().st_mode & 0o777 == 0o700
    elif case=="collision":
        assert output.read_bytes()==b"original"
    else:
        assert not output.exists()
    expected = ["query","archive","verify","extract"]
    if case in ("unset","absent","replace","changed","default-none","default-conflict",
                "default-empty","default-project","default-wait","default-swap"):
        expected=[]
    elif case in ("missing","default-query"):
        expected=expected[:1]
    elif case=="verify":
        expected=expected[:3]
    elif not success and case not in ("wrong-leaf","late","default-publish"):
        expected=expected[:2]
    got=events.read_text().splitlines() if events.exists() else []
    assert got==expected, (case,got,expected)


if __name__ == "__main__":
    assert sys.platform=="linux" and os.geteuid()!=0
    with tempfile.TemporaryDirectory() as tmp:
        root=Path(tmp).resolve()
        program=build(root)
        cases=("mac","iphone","unset","absent","replace","changed","missing","compile","relock",
               "switch","file-relock","wrong-path","wrong-id","link","platform","verify","wrong-leaf","late","collision",
               "default-mac","default-iphone","default-none","default-conflict","default-empty","default-project",
               "default-wait","default-swap","default-query","default-build","default-publish")
        with ThreadPoolExecutor(max_workers=3) as pool:
            list(pool.map(lambda name: check(root/name,program),cases))
        print(f"Verified {len(cases)} simulated Xcode archive scenarios including relock, identity, cleanup and no overwrite.")
