"""Offline integration regression for the iPhone install coordinator. No Apple tools or devices."""

import datetime
import json
import os
from pathlib import Path
import plistlib
import re
import select
import shutil
import subprocess
import sys
import tempfile
import time

UDID = "00008110-0a11223344556677"
CORE = "01020304-df01-4e17-94e3-000123456789"
BUNDLE = "org.example.devkey"
TEAM = "TEAM000001"
LABEL = "Apple Development: PRIVATE_TEST_ACCOUNT"
LEAF = b"public fixture, not a signing certificate"
FAKE = (Path(__file__).resolve().parent / "fixtures/iphone-tools.py").read_text()


def build(checkout, tmp):
    # The fixture only runs on Linux. No production entry point is exposed:
    # this crate uses an isolated target directory and fixed synthetic inputs.
    shutil.copyfile(checkout / "LICENSE", tmp / "LICENSE")
    tmp = tmp / "xtask"
    tmp.mkdir()
    shutil.copyfile(checkout / "xtask" / "Info.plist", tmp / "Info.plist")
    tools = tmp / "fakes"
    tools.mkdir()
    source = tmp / "src"
    source.mkdir()
    for f in ["Cargo.lock", "Cargo.toml"]:
        shutil.copyfile(checkout / "xtask" / f, tmp / f)
    for command in ["security", "xcrun", "codesign", "lipo", "ditto", "nsh"]:
        mock = tools / command
        mock.write_text("#!" + sys.executable + " -I\n" + FAKE)
        mock.chmod(0o700)
    # Stub the OS metadata reader and external tool paths. Production
    # has no flag or environment switch for supplying status readings.
    (source / "signing").mkdir()
    # Substitute the default-file selector only in the disposable Linux tree.
    # The second file can become the new default without replacing the first.
    (source / "signing/default_file.rs").write_text(r"""
impl super::Keychain {
    pub(crate) fn current_default() -> Option<Self> {
        let base = std::env::current_dir().ok()?;
        std::fs::write(base.join("default-read"),b"seen").ok()?;
        if base.ends_with("chain-unselected") { return None; }
        let changed = base.join("changed").exists() ||
            (base.ends_with("chain-default-switch") && base.join("queries").exists());
        let path = base.join(if changed { "other.keychain-db" } else { "PRIVATE_TEST_keys with spaces.keychain-db" });
        Self::resolve(None, Some(&path)).ok()
    }
}
""")
    (source / "signing/status.rs").write_text(r"""
pub(super) fn unlocked(file: &super::File) -> Option<bool> {
    let base = file.path.parent().unwrap();
    match base.file_name().unwrap().to_str().unwrap() {
        "chain-initial-lock" => Some(false),
        "chain-query-transient" if base.join("locked").exists() => {
            std::fs::write(base.join("sampled-lock"), b"seen").unwrap();
            Some(false)
        },
        name if name.starts_with("chain-wait-") && name != "chain-wait-cli" => {
            std::fs::write(base.join("sample"), b"seen").unwrap();
            Some(base.join("release").exists())
        },
        "chain-query-lock" | "chain-failed-lock" | "chain-sign-relock" => Some(!base.join("locked").exists()),
        "chain-sign-unknown" if base.join("lost").exists() => None,
        "chain-unknown" => None,
        "chain-relock" => Some(!base.join("events").exists() ||
            !std::fs::read_to_string(base.join("events")).unwrap().contains("package")),
        _ => Some(true),
    }
}
""")
    # Copy the distribution submodules as a tree. The iOS coordinator also
    # compiles the Mac distribution module, even though it never calls Apple.
    src = checkout / "xtask/src"
    distribution = sorted((src / "distribution").rglob("*.rs"))
    for name in [
        "ios.rs",
        "signing.rs",
        "signing/keychain.rs",
        "signing/failure.rs",
        "signing/stability.rs",
        "signing/package.rs",
        "signing/screen.rs",
        "signing/trial.rs",
        "ios/install.rs",
        "ios/install/upgrade.rs",
        "preflight.rs",
        "prebuild.rs",
        "prebuild/staging.rs",
        "distribution.rs",
        *(file.relative_to(src).as_posix() for file in distribution),
    ]:
        file = source / name
        file.parent.mkdir(parents=True, exist_ok=True)
        text = (src / name).read_text()
        for exe in ["security", "xcrun", "codesign", "lipo", "ditto"]:
            text = text.replace('"/usr/bin/' + exe + '"', json.dumps(str(tools / exe)))
        if name == "signing/package.rs":
            # A finite pause only in this Linux fixture. Production has no override.
            token = "SigningWait::new(120,"
            assert text.count(token) == 1
            text = text.replace(token, "SigningWait::new(6,")
        if name == "signing.rs":
            # Shorten the deadlines only in this isolated copy. No production override.
            limit = "const QUERY_LIMIT: Duration = Duration::from_secs(30);"
            assert text.count(limit) == 1
            text = text.replace(limit, limit.replace("(30)", "(3)"))
            for actual, short in [(300, 6), (15, 4)]:
                value = f"Duration::from_secs({actual})"
                assert text.count(value) == 1
                text = text.replace(value, f"Duration::from_secs({short})")
        if name in ("ios.rs", "ios/install.rs", "signing.rs"):
            assert '"/usr/bin/' not in text or (
                "/usr/bin/id" in text and text.count('"/usr/bin/') == 1
            )
        file.write_text(text)
    (source / "main.rs").write_text(r"""
#![allow(dead_code)]
#[path = "../../devkey/console.rs"]
mod console;
#[path = "../../devkey/src/clock.rs"]
mod clock;
mod distribution;
mod preflight;
mod prebuild;
mod ios;
mod signing;
use anyhow::{Result,ensure};
use std::{path::Path,process::Command};
const TARGET:&str="aarch64-apple-darwin";
fn services(_:bool) -> impl Iterator<Item = &'static (&'static str, &'static [u8])> {
    std::iter::empty()
}
fn run(cmd: &mut Command) -> Result<()> {
    ensure!(cmd.status()?.success(),"mock returned failure");
    Ok(())
}
fn build_mac(_: &Path, dir: &Path, release: bool) -> Result<std::path::PathBuf> {
    ensure!(release && std::env::args().nth(1).as_deref()==Some("mac-wait"),"unexpected Mac build");
    let app=dir.join("DevKey.app");
    let helpers=app.join("Contents/Helpers");
    std::fs::create_dir_all(&helpers)?;
    std::fs::write(helpers.join("devkey"),b"fixture")?;
    Ok(app)
}
fn signed_mac(_: &Path, _: &Path, _: Option<signing::Keychain>) -> Result<std::path::PathBuf> {
    panic!("unexpected Mac signing in iPhone harness")
}
fn main()->Result<()> {
    let root=Path::new("project").canonicalize()?;
    if std::env::args().nth(1).as_deref()==Some("prebuild") {
        return prebuild::run(&root,prebuild::Target::Iphone);
    }
    let out=Path::new("build").canonicalize()?;
    if std::env::args().nth(1).as_deref()==Some("mac-wait") {
        let wait=if std::env::args().nth(2).as_deref()==Some("default") {
            prebuild::Wait::DefaultDesktop
        } else {prebuild::Wait::Desktop};
        let selected=prebuild::package_keychain(&root,prebuild::Target::Mac,wait)?;
        let identity=selected.identity(&distribution::identity(&distribution::expected_team()?)?)?;
        let app=build_mac(&root,&out,true)?;
        return distribution::sign_bundle(&app,&selected,&identity,true);
    }
    if let Some(flag @ ("package-wait" | "desktop-wait" | "default-wait"))=std::env::args().nth(1).as_deref() {
        let wait=match flag {
            "default-wait"=>prebuild::Wait::DefaultDesktop,
            "desktop-wait"=>prebuild::Wait::Desktop,
            _=>prebuild::Wait::File,
        };
        let selected=prebuild::package_keychain(&root,prebuild::Target::Iphone,wait)?;
        let device=ios::Device::check(&root,selected)?;
        return ios::package(&root,&out,Some(&device)).map(|_|());
    }
    let previous = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    ios::install::build_and_install(&root,&out,ios::Device::check(&root,signing::Keychain::configured(&root)?)?,previous.as_deref())
}
""")
    # Compile the standalone command against the same isolated path substitutions
    # and metadata stub. Never offer an alternate executable path in production.
    examples = tmp / "examples"
    examples.mkdir()
    (examples / "support").mkdir()
    for filename in ["build_status.rs", "identity_wait.rs", "build_review.rs", "xcode_failure.rs"]:
        shutil.copyfile(checkout / "xtask/examples/support" / filename, examples / "support" / filename)
    # The fixture is Linux-only. Replace just the console sensor with an
    # explicit lock signal. Only the joint review cases simulate recovery.
    # Its private session ID must never escape.
    (tmp.parent / "devkey/src").mkdir(parents=True)
    shutil.copyfile(checkout / "devkey/src/clock.rs", tmp.parent / "devkey/src/clock.rs")
    (tmp.parent / "devkey/console.rs").write_text(
        r"""
pub(super) fn current(_: u32) -> Option<(u32, bool)> {
    let base = std::env::current_dir().ok()?;
    if let Some(case) = base.file_name()?.to_str()?.strip_prefix("chain-screen-") {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        std::fs::write(base.join(format!("sample-{n}")), []).ok()?;
        match case {
            "switch" if n > 0 => return Some((483714, false)),
            "timeout" => return Some((483713, true)),
            "busy" => std::thread::sleep(std::time::Duration::from_secs(30)),
            _ => {}
        }
        // Only the cycle scenario relocks. An extra sample during a slow
        // successful process exit must still observe the unlocked desktop.
        return Some((483713, n == 0 || (case=="cycle" && n==2)));
    }
    std::fs::write(base.join("console-read"), []).ok()?;
    if let Some(case)=base.file_name()?.to_str()?.strip_prefix("chain-wait-package-desktop-") {
        if case=="absent" {return None;}
        if case=="switch" && base.join("sample").exists(){return Some((483714,false));}
        if case=="lost" && base.join("release").exists(){return None;}
        let transient=base.join("during-tool").exists();
        if transient {std::fs::write(base.join("saw-transient"),[]).ok()?;}
        return Some((483713, transient || !base.join("desktop").exists()));
    }
    let review = base.parent()?.ends_with("review");
    Some((483713, !review || !base.join("desktop").exists()))
}
"""
    )
    probe = "devkey-signing-check.rs"
    text = (checkout / "xtask/examples" / probe).read_text()
    guard = 'cfg!(all(target_os = "macos", target_arch = "aarch64"))'
    assert text.count(guard) == 1
    (examples / probe).write_text(text.replace(guard, "true"))
    # This is a synthetic fixture binary. Never reuse or overwrite the real xtask target.
    target = tmp / "target"
    subprocess.run(
        ["cargo", "build", "--quiet", "--locked", "--offline", "--bins", "--examples", "--target-dir", target],
        cwd=tmp,
        check=True,
    )
    return target / "debug" / "devkey-xtask", tools


def check_offline_log(exe, tmp):
    # The enabled test sensors leave files on any read. Reviewing a saved
    # log must not consult the current console or either keychain.
    base = tmp / "chain-wait-log"
    base.mkdir()
    key = base / "PRIVATE_TEST_keys with spaces.keychain-db"
    key.write_bytes(b"fixture")
    key.chmod(0o600)
    probe = exe.parent / "examples" / "devkey-signing-check"
    env = dict(PATH="/usr/bin:/bin", HOME=str(base), TRIAL=str(base),
               DEVKEY_SIGNING_KEYCHAIN=str(key), DEVKEY_IOS_IDENTITY=LABEL)
    result = subprocess.run([probe, "explain-xcode"], cwd=base, env=env, timeout=5, capture_output=True,
                            input=b"    /usr/bin/codesign --force --sign PRIVATE\n"
                                  b"PRIVATE: errSecInteractionNotAllowed\n"
                                  b"Command CodeSign failed with a nonzero exit code\n")
    assert result.returncode == 2 and not result.stderr and b"PRIVATE" not in result.stdout
    report = json.loads(result.stdout)
    assert not any(report[k] for k in ("keychainChecked", "screenChecked", "signingTested", "retryAllowed"))
    assert [f["diagnostic"] for f in report["findings"]] == ["interactionBlocked"]
    assert list(base.iterdir()) == [key] and key.read_bytes() == b"fixture"
    print("Verified Xcode log review without console, keychain or tool access.")


def check_prebuild(exe, tools, tmp):
    # A selected signing keychain cannot be inspected in this fixture.
    # A normal device preflight must stop on it, the cache-only build must
    # not even invoke the status reader. Keep the descriptor paths invalid.
    cases = {
        "default": ["version","package","arch"],
        "custom": ["version","package","arch"],
        "bad-version": ["version"],
        "bad-id": ["version"],
        "bad-arch": ["version","package","arch"],
        "embedded": ["version","package","arch"],
        "stamped": ["version","package","arch"],
        "compile-error": ["version","package"],
    }
    for name, expected in cases.items():
        base = tmp / ("prebuild-" + name)
        (base / "project" / "phone").mkdir(parents=True)
        temp = base / "temporary path"
        temp.mkdir()
        values = dict(PATH=str(tools), HOME=str(base), TRIAL=str(base), TMPDIR=str(temp),
                      TARGET=UDID, CORE=CORE, LABEL=LABEL, BUNDLE="dev.devkey.phone" if name == "default" else BUNDLE,
                      DEVKEY_MAC_IDENTITY="PRIVATE_TEST_MAC", DEVKEY_NOTARY_PROFILE="PRIVATE_TEST_NOTARY",
                      DEVKEY_IOS_IDENTITY=LABEL, DEVKEY_APPLE_TEAM_ID=TEAM, DEVKEY_IOS_UDID=UDID,
                      DEVKEY_IOS_PROFILE="PRIVATE_TEST_MISSING", DEVKEY_SIGNING_KEYCHAIN="PRIVATE_TEST_INVALID")
        if name != "default":
            values["DEVKEY_IOS_ID"] = "--sign.private" if name == "bad-id" else BUNDLE
        result = subprocess.run([exe, "prebuild"], cwd=base, env=values, input=b"no-interaction",
                                capture_output=True, timeout=15)
        ok = name in ("default","custom")
        assert result.returncode == (0 if ok else 1), (name,result.stderr[:160])
        assert (base / "events").read_text().splitlines() == expected, name
        assert not (base / "queries").exists() and not (base / "project" / "dist").exists()
        assert not list(temp.iterdir()), name
        assert (b"prebuild iphone passed" in result.stdout) == ok
        for marker in ["PRIVATE_TEST", UDID, TEAM, "--sign.private"]:
            assert marker.encode() not in result.stdout + result.stderr
    print(f"Verified {len(cases)} device prebuild cases without signing, profile lookup or install.")



def check_wait_probe(exe, tmp, review=False, default=False):
    probe = exe.parent / "examples" / "devkey-signing-check"
    tool = "wait_for_build_review" if review else "wait_for_build_identity"
    if default:
        tool = "wait_for_default_build_review" if review else "wait_for_default_build_identity"
        tmp = tmp / "default"
    cases = ["cli", "release", "blocked", "replace", "relock", "transient", "cancel", "eof", "bad-label"]
    if default and not review:
        cases += ["switch", "during-query", "missing"]
    for case in cases:
        scenario = {"relock": "chain-query-lock", "transient": "chain-query-transient",
                    "during-query": "chain-default-switch", "missing": "chain-absent"}
        base = tmp / ("review" if review else "wait") / scenario.get(case, "chain-wait-" + case)
        base.mkdir(parents=True)
        key = base / "PRIVATE_TEST_keys with spaces.keychain-db"
        key.write_bytes(b"fixture")
        key.chmod(0o600)
        target = "mac" if default and not review and case in ("cli", "release", "during-query", "missing") else "ios"
        label = "Developer ID Application: PRIVATE_TEST" if target == "mac" else LABEL
        if case == "bad-label":
            label = "bad"
        env = dict(PATH="/usr/bin:/bin", HOME=str(base), TRIAL=str(base), TARGET=UDID,
                   CORE=CORE, BUNDLE=BUNDLE, LABEL=label, DEVKEY_SIGNING_KEYCHAIN=str(key))
        env[f"DEVKEY_{target.upper()}_IDENTITY"] = label
        mode = "wait" if case in ("cli", "bad-label", "relock", "transient", "during-query", "missing") else "mcp-wait"
        if case in ("switch", "during-query"):
            other = base / "other.keychain-db"
            other.write_bytes(b"new default")
            other.chmod(0o600)
        if review:
            mode += "-review"
            if case in ("cli", "relock", "transient"):
                (base / "desktop").touch()
        command = [probe, mode, target]
        if default:
            del env["DEVKEY_SIGNING_KEYCHAIN"]
            command.append("--default-file")
        proc = subprocess.Popen(command, cwd=base, env=env, stdin=subprocess.PIPE,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

        def send(n, method, **params):
            obj = dict(jsonrpc="2.0", method=method, params=params)
            if n is not None:
                obj["id"] = n
            proc.stdin.write(json.dumps(obj) + "\n")
            proc.stdin.flush()

        def receive(n):
            assert select.select([proc.stdout], [], [], 10)[0], case
            line = proc.stdout.readline()
            assert "PRIVATE" not in line and "483713" not in line
            message = json.loads(line)
            assert message["id"] == n, case
            return message["result"]

        def report(wait, state, identity="notChecked"):
            expected = dict(target=target, wait=wait, signingKeychain=state, identity=identity,
                            signingTested=False, resumeAllowed=False)
            if default:
                expected["keychainSource"] = "defaultFile"
            if not review and case in ("relock", "transient"):
                expected["interruption"] = "keychainRelocked"
            if review:
                expected.update(screen="noLockSignal" if wait == "stable" else "unknown",
                                uiTested=False, screenLockObserved=case in ("release", "blocked", "replace"),
                                keychainLockObserved=case in ("release", "blocked", "replace", "relock", "transient"))
                if wait == "interrupted":
                    expected.update(signingKeychain="unavailable",
                                    interruption="keychainRelocked" if case in ("relock", "transient") else "keychainUnavailable")
            return expected

        try:
            queries = base / "queries"
            if mode in ("mcp-wait", "mcp-wait-review"):
                send(1, "initialize")
                receive(1)
                send(2, "tools/list")
                assert [t["name"] for t in receive(2)["tools"]] == [tool]
                for i, (name, args) in enumerate([
                    ("get_build_signing_status", {}), (tool, {"path": "PRIVATE"}),
                    (tool, {"seconds": 1}), (tool, {"target": "mac"})], 3):
                    send(i, "tools/call", name=name, arguments=args)
                    assert receive(i)["isError"]
                assert not (base / "sample").exists()
                send(7, "tools/call", name=tool, arguments={})
                for _ in range(100):
                    if (base / "sample").exists():
                        break
                    time.sleep(0.05)
                assert (base / "sample").exists() and not queries.exists()
                send(8, "ping")
                assert receive(8) == {}
                send(9, "tools/call", name=tool, arguments={})
                assert receive(9)["isError"] and not queries.exists()
                if case == "cancel":
                    send(None, "notifications/cancelled", requestId=7)
                    send(10, "ping")
                    assert receive(10) == {}
                    (base / "release").touch()
                elif case == "switch":
                    # The original file remains accessible. Never follow a new default.
                    (base / "changed").touch()
                elif case == "replace":
                    key.rename(base / "original")
                    key.write_bytes(b"changed")
                    key.chmod(0o600)
                elif case in ("release", "blocked"):
                    (base / "release").touch()
                    if review:
                        if case == "release":
                            # File-only stability must not launch an identity lookup.
                            time.sleep(3)
                            assert proc.poll() is None and not queries.exists()
                        (base / "desktop").touch()
                if case in ("release", "replace", "switch", "blocked"):
                    expected = {"release": report("stable", "unlocked", "visible"),
                                "blocked": report("stable", "unlocked", "interactionBlocked"),
                                "switch": report("interrupted", "invalid"),
                                "replace": report("interrupted", "invalid")}[case]
                    value = receive(7)
                    assert not value["isError"]
                    assert expected == value["structuredContent"] == json.loads(value["content"][0]["text"])
                if case != "eof":
                    send(11, "tools/call", name=tool, arguments={})
                    assert receive(11)["isError"]
                out, err = proc.communicate(timeout=6)
                assert not out and not err and proc.returncode == 0, case
            else:
                out, err = proc.communicate(timeout=10)
                assert not err and "PRIVATE" not in out and "483713" not in out
                expected = {"cli": report("stable", "unlocked", "visible"),
                            "relock": report("interrupted", "locked"),
                            "transient": report("interrupted", "unavailable"),
                            "during-query": report("interrupted", "unavailable"),
                            "missing": report("stable", "unlocked", "missing"),
                            "bad-label": report("invalidLabel", "unavailable")}[case]
                assert proc.returncode == (0 if case == "cli" else 2) and json.loads(out) == expected, case
            if case == "transient":
                assert (base / "sampled-lock").exists() and not (base / "locked").exists()
            recorded = queries.read_text().splitlines() if queries.exists() else []
            assert recorded == (["find-identity"] if case in ("cli", "release", "relock", "transient", "blocked", "during-query", "missing") else []), case
            assert not (base / "events").exists()
            assert (base / "default-read").exists() == default
            if not review:
                assert not (base / "console-read").exists()
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
    if default and not review:
        print(f"Verified {len(cases)} default-file identity waits without console access or signing.", flush=True)
        return
    if default:
        print("Verified nine default-file CLI and MCP joint waits under simulated locks.", flush=True)
        return
    if review:
        print("Verified nine isolated desktop and signing identity waits including delayed desktop recovery.", flush=True)
        return
    print("Verified nine isolated identity waits with blocked interaction, cancellation, EOF, relock and file replacement.", flush=True)


def check_probe(exe, tmp, default=False):
    probe = exe.parent / "examples" / "devkey-signing-check"
    cases = [
        ("chain-ok", "ios", "unlocked", "visible"),
        ("chain-mac", "mac", "unlocked", "visible"),
        ("chain-absent", "ios", "unlocked", "missing"),
        ("chain-blocked", "mac", "unlocked", "interactionBlocked"),
        ("chain-cancelled", "ios", "unlocked", "cancelled"),
        ("chain-failed-lock", "mac", "locked", "notChecked"),
        ("chain-large-diagnostic", "ios", "unlocked", "unavailable"),
        ("chain-diagnostic-path", "mac", "unlocked", "unavailable"),
        ("chain-duplicate-identity", "ios", "unlocked", "ambiguous"),
        ("chain-initial-lock", "ios", "locked", "notChecked"),
        ("chain-query-lock", "ios", "locked", "notChecked"),
        ("chain-unknown", "ios", "unavailable", "notChecked"),
        ("chain-large-identity", "ios", "unlocked", "unavailable"),
        ("chain-slow-identity", "mac", "unlocked", "timedOut"),
        ("chain-bad-label", "mac", "unlocked", "invalidLabel"),
        ("chain-unselected", "mac", "notSelected", "notChecked"),
    ]
    if default:
        tmp = tmp / "default"
        cases[-1] = ("chain-unselected", "mac", "invalid", "notChecked")
        cases.append(("chain-default-switch", "ios", "invalid", "notChecked"))
    for mode in (["diagnose", "mcp"] if default else ["probe", "diagnose", "mcp"]):
        extra = [("chain-file-replaced", "mac", "invalid", "notChecked")] if mode == "mcp" else []
        if default and mode == "mcp":
            extra.append(("chain-default-changed", "ios", "invalid", "notChecked"))
        for case, target, state, outcome in cases + extra:
            base = tmp / mode / case
            base.mkdir(parents=True)
            keychain = base / "PRIVATE_TEST_keys with spaces.keychain-db"
            keychain.write_bytes(b"fixture")
            keychain.chmod(0o600)
            label = LABEL if target == "ios" else "Developer ID Application: PRIVATE_TEST"
            env = dict(PATH="/usr/bin:/bin", HOME=str(base), TRIAL=str(base), TARGET=UDID,
                       CORE=CORE, BUNDLE=BUNDLE, LABEL=label)
            if default:
                other = base / "other.keychain-db"
                other.write_bytes(b"different file")
                other.chmod(0o600)
            elif case != "chain-unselected":
                env["DEVKEY_SIGNING_KEYCHAIN"] = str(keychain)
            env[f"DEVKEY_{target.upper()}_IDENTITY"] = "bad" if case == "chain-bad-label" else label
            expected = dict(signingKeychain=state, identity=outcome, signingTested=False)
            command = [probe, target] if mode == "probe" else [probe, mode, target]
            if default:
                expected["keychainSource"] = "defaultFile"
                command.append("--default-file")
                conflict = subprocess.run(command, cwd=base, env=dict(env, DEVKEY_SIGNING_KEYCHAIN=str(keychain)),
                                          input=b"", capture_output=True, timeout=6)
                assert conflict.returncode == 1 and not conflict.stdout and b"PRIVATE" not in conflict.stderr
                assert not (base / "default-read").exists() and not (base / "queries").exists()
            if mode != "probe":
                expected.update(target=target, screen="locked", resumeAllowed=False, uiTested=False)
            if mode == "mcp":
                def request(n, method, **params):
                    return json.dumps(dict(jsonrpc="2.0", id=n, method=method, params=params)) + "\n"

                def call(n, **args):
                    tool = "get_default_build_signing_status" if default else "get_build_signing_status"
                    return request(n, "tools/call", name=tool, arguments=args)

                with subprocess.Popen(command, cwd=base, env=env, stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as proc:
                    proc.stdin.write(request(1, "initialize"))
                    proc.stdin.flush()
                    assert select.select([proc.stdout], [], [], 6)[0]
                    init = proc.stdout.readline()
                    assert "PRIVATE" not in init and json.loads(init)["id"] == 1
                    assert not (base / "queries").exists()
                    if case == "chain-default-changed":
                        (base / "changed").touch()
                    if case == "chain-file-replaced":
                        keychain.rename(base / "original")
                        keychain.write_bytes(b"replacement")
                        keychain.chmod(0o600)
                    output, errors = proc.communicate(call(2, path="PRIVATE") + call(3) + call(4), timeout=12)
                    assert proc.returncode == 0 and not errors
                    assert "PRIVATE" not in output and "483713" not in output
                    bad, good, replay = [json.loads(row)["result"] for row in output.splitlines()]
                    assert bad["isError"] and not good["isError"] and replay["isError"]
                    assert json.loads(good["content"][0]["text"]) == good["structuredContent"] == expected, case
            else:
                result = subprocess.run(command, cwd=base, env=env, input=b"", capture_output=True, timeout=12)
                assert not result.stderr and result.returncode == (0 if mode == "probe" and outcome == "visible" else 2), case
                assert json.loads(result.stdout) == expected, case
                assert b"PRIVATE" not in result.stdout and b"483713" not in result.stdout
            assert (base / "default-read").exists() == default
            assert not (base / "events").exists(), case
            seen = (base / "queries").read_text().splitlines() if (base / "queries").exists() else []
            assert seen == (["find-identity"] if state == "unlocked" and outcome != "invalidLabel"
                            or case in ("chain-query-lock", "chain-failed-lock", "chain-default-switch") else []), case
    if default:
        print("Verified 36 default-file CLI and MCP probes, including selection changes and conflicting selectors.", flush=True)
        return
    print("Verified 16 isolated signing visibility cases without codesign.")
    print("Verified 33 combined CLI and MCP diagnostics under a simulated lock without signing.")


QUERY_FAILURES = {
    "chain-blocked": b"identity lookup could not use user interaction",
    "chain-cancelled": b"identity lookup was cancelled",
    "chain-failed-lock": b"signing keychain is locked",
    "chain-large-diagnostic": b"query exceeded output limit",
    "chain-diagnostic-path": b"cannot query signing identities",
    "chain-query-lock": b"signing keychain is locked",
    "chain-slow-profile": b"profile decoding timed out",
    "chain-slow-identity": b"identity lookup timed out",
    "chain-large-identity": b"query exceeded output limit",
    "chain-duplicate-identity": b"ambiguous signing identity",
}


SCREEN = {
    "chain-screen-cycle": b"last=noLockSignal sawLock=true sawClearAfterLock=true sawRelock=true",
    "chain-screen-switch": b"unavailable",
    "chain-screen-timeout": b"last=locked sawLock=true sawClearAfterLock=false sawRelock=false",
    "chain-screen-busy": b"notSampled",
    "chain-screen-ok": b"last=noLockSignal sawLock=true sawClearAfterLock=true sawRelock=false",
}
SIGN_FAILURES = {
    **{name: (b"errSecInternalComponent", b"was unlocked at the post-failure check")
       for name in SCREEN if name not in {"chain-screen-ok", "chain-screen-timeout"}},
    "chain-screen-timeout": (b"codesign timed out", b"was unlocked at the post-failure check"),
    "chain-locked": (b"requires user interaction", b"was unlocked at the post-failure check"),
    "chain-sign-relock": (b"errSecInternalComponent", b"was locked at the post-failure check"),
    "chain-sign-unknown": (b"was cancelled", b"status was unavailable at the post-failure check"),
    "chain-sign-swap": (b"authentication failure", b"cannot verify the original signing keychain file"),
    "chain-sign-path": (b"timestamp service", b"was unlocked at the post-failure check"),
    "chain-sign-large": (b"codesign failed. Verify signing settings", b"was unlocked at the post-failure check"),
}


UPGRADE_BLOCKED = ["upgrade-team", "upgrade-prefix", "upgrade-extra", "upgrade-group",
                   "upgrade-release", "upgrade-signature", "upgrade-bundle",
                   "upgrade-no-id", "upgrade-access", "upgrade-link", "upgrade-push"]


def previous_build(tmp, base, case):
    # Use the complete synthetic development output from the earlier successful
    # installation. Only the fake codesign tool consumes the separate rights file.
    old = base / "previous"
    old.mkdir(mode=0o700)
    source = tmp / "ok/build"
    shutil.copytree(source / "verify", old / "verify")
    app = old / "verify/Payload/DevKey.app"
    info = plistlib.loads((app / "Info.plist").read_bytes())
    marker = info["DevKeyDevelopmentBuildID"]
    rights = plistlib.loads((source / "DevKey.entitlements").read_bytes())
    if case == "upgrade-team":
        rights["com.apple.developer.team-identifier"] = "TEAM000002"
    if case == "upgrade-prefix":
        rights["application-identifier"] = "PREFIX0001." + BUNDLE
        rights["keychain-access-groups"] = [rights["application-identifier"]]
    if case == "upgrade-extra":
        rights["keychain-access-groups"].append(TEAM + ".second")
    if case == "upgrade-group":
        rights["keychain-access-groups"] = [TEAM + ".*"]
    if case == "upgrade-release":
        rights["get-task-allow"] = False
    if case in ("upgrade-apns", "upgrade-push"):
        rights["aps-environment"] = "development" if case == "upgrade-apns" else "production"
    if case == "upgrade-bundle":
        info["CFBundleIdentifier"] = "org.example.other"
    if case == "upgrade-no-id":
        del info["DevKeyDevelopmentBuildID"]
    (old / "rights").write_bytes(plistlib.dumps(rights))
    (app / "Info.plist").write_bytes(plistlib.dumps(info))
    if case == "upgrade-access":
        old.chmod(0o755)
    if case == "upgrade-link":
        (app / "DevKey").rename(old / "binary")
        (app / "DevKey").symlink_to(old / "binary")
    return old, marker


def check_packaging_wait(exe, base, env, keychain, scenario):
    warm = ["version", "package", "arch"]
    temp = base / "scratch"
    temp.mkdir()
    env["TMPDIR"] = str(temp)
    if scenario == "unset":
        env.pop("DEVKEY_SIGNING_KEYCHAIN")
    proc = subprocess.Popen([exe, "package-wait"], cwd=base, env=env,
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def records(file):
        path = base / file
        return path.read_text().splitlines() if path.exists() else []

    try:
        if scenario not in ("unset", "compile"):
            deadline = time.monotonic() + 12
            while not (base / "sample").exists() and proc.poll() is None and time.monotonic() < deadline:
                time.sleep(0.02)
            assert (base / "sample").exists(), scenario
            assert records("events") == warm and not records("queries"), scenario
            assert not list(temp.iterdir()) and not list((base / "build").iterdir())
            if scenario == "swap":
                keychain.rename(base / "original")
                keychain.write_bytes(b"another")
                keychain.chmod(0o600)
            elif scenario == "cancel":
                proc.terminate()
            if scenario not in ("timeout", "cancel"):
                (base / "release").touch()
        out, err = proc.communicate(timeout=15)
        assert (proc.returncode == 0) == (scenario == "ok"), (scenario, err[-300:])
        assert b"PRIVATE_TEST" not in out + err and b"INSTALL" not in err
        assert not (base / "console-read").exists() and not (base / "default-read").exists()
        assert (base / "build/DevKey.ipa").is_file() == (scenario == "ok")
        assert not list(temp.iterdir())
        expected = {"unset": [], "compile": warm[:2], "ok": warm + ["package", "arch", "sign", "verify", "verify", "arch"],
                    "relock": warm + ["package", "arch"], "failed": warm + ["package", "arch", "sign"]}
        assert records("events") == expected.get(scenario, warm), (scenario, records("events"))
        assert records("queries") == (["cms", "find-identity"] if scenario in ("ok","relock","failed") else [])
        if scenario == "timeout":
            assert "等待签名钥匙串超时" in err.decode()
        if scenario == "ok":
            assert b"Waiting up to 120s" in err and b"Verified development IPA" in out
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()


def check_desktop_wait(exe, base, env, keychain, case):
    default = case.startswith("default-")
    if default:
        case = case.removeprefix("default-")
        if case != "conflict":
            env.pop("DEVKEY_SIGNING_KEYCHAIN")
        (base/"other.keychain-db").touch(mode=0o600)
    warm = ["version", "package", "arch"]
    built = warm + ["package", "arch"]
    signed = built + ["sign"]
    success = case in ("desktop-first", "file-first")
    temp = base / "scratch"
    temp.mkdir()
    env["TMPDIR"] = str(temp)
    if case == "unset":
        env.pop("DEVKEY_SIGNING_KEYCHAIN")

    def records(file):
        path = base / file
        return path.read_text().splitlines() if path.exists() else []

    proc = subprocess.Popen([exe, "default-wait" if default else "desktop-wait"], cwd=base, env=env, stdin=subprocess.DEVNULL,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        if case not in ("unset", "absent", "conflict"):
            deadline = time.monotonic() + 12
            while not (base / "sample").exists() and proc.poll() is None and time.monotonic() < deadline:
                time.sleep(0.02)
            assert (base / "sample").exists() and (base / "console-read").exists(), case
            assert records("events") == warm and not records("queries"), case
            assert not list(temp.iterdir()) and not list((base / "build").iterdir())
            if case == "swap":
                keychain.rename(base / "original")
                keychain.write_bytes(b"another")
                keychain.chmod(0o600)
            if case == "new-default":
                (base / "changed").touch()
            if case == "cancel":
                proc.terminate()
            first = "desktop" if case == "desktop-first" else "release"
            (base / first).touch()
            if success:
                time.sleep(2.3)
                assert not records("queries") and proc.poll() is None, case
            if case != "timeout":
                (base / ("release" if first == "desktop" else "desktop")).touch()
        out, err = proc.communicate(timeout=16)
        assert (proc.returncode == 0) == success, (case, err[-300:])
        assert not any(v in out + err for v in (b"PRIVATE_TEST", b"483713", b"483714", b"INSTALL", UDID.encode()))
        assert (base / "default-read").exists() == (default and case != "conflict")
        assert not list(temp.iterdir())
        assert (base / "build/DevKey.ipa").is_file() == success
        expected = {"unset": [], "absent": [], "conflict": [], "after-lookup": warm, "after-submit":signed, "relock": built, "after-sign": signed, "sign-pulse": signed}
        events = signed + ["verify", "verify", "arch"] if success else expected.get(case, warm)
        assert records("events") == events, (case, records("events"))
        queried = success or case in ("relock", "query-pulse", "sign-pulse", "after-sign", "after-lookup", "after-submit")
        assert records("queries") == (["cms", "find-identity"] if queried else []), case
        if case in ("sign-pulse", "query-pulse"):
            assert (base / "saw-transient").exists() and b"locked again" in err
        if case == "timeout":
            assert "等待原桌面和所选签名钥匙串超时" in err.decode()
        if case == "file-first":
            assert b"screen=locked signingKeychain=unlocked" in err
        if case == "desktop-first":
            assert b"screen=noLockSignal signingKeychain=locked" in err
        if success:
            assert b"screen=noLockSignal signingKeychain=unlocked" in err and b"Verified development IPA" in out
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()


def check_mac_wait(exe, base, env, case):
    # Same two signing calls as the real release. No Apple credentials, compiler,
    # notary service, ZIP or signature verification is substituted for a release.
    env["DEVKEY_MAC_IDENTITY"] = env["LABEL"] = f"Developer ID Application: PRIVATE_TEST ({TEAM})"
    default = case.startswith("default-")
    if default:
        case = case.removeprefix("default-")
        env.pop("DEVKEY_SIGNING_KEYCHAIN")
        (base/"other.keychain-db").touch(mode=0o600)
    temp = base / "scratch"
    temp.mkdir()
    env["TMPDIR"] = str(temp)
    (base / "release").touch()
    (base / "desktop").touch()
    result = subprocess.run([exe, "mac-wait"] + (["default"] if default else []), cwd=base, env=env, stdin=subprocess.DEVNULL,
                            capture_output=True, timeout=15)
    assert (result.returncode == 0) == (case == "ok"), (case, result.stderr[-300:])
    assert not any(v in result.stdout + result.stderr for v in (b"PRIVATE_TEST", b"483713", b"483714"))
    assert (base / "queries").read_text().splitlines() == ["find-identity"]
    assert not list(temp.iterdir()) and (base / "default-read").exists() == default
    events = (base / "events").read_text().splitlines()
    assert events == (["helper", "app"] if case in ("ok", "app-pulse") else ["helper"]), (case, events)
    if case.endswith("-pulse"):
        assert (base / "saw-transient").exists() and b"locked again" in result.stderr


def check(exe, tools, tmp, name, seen):
    base = tmp / name
    (base / "project" / "phone").mkdir(parents=True)
    (base / "build").mkdir()
    profile = base / "stub.mobileprovision"
    now = datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)
    profile.write_bytes(
        plistlib.dumps(
            dict(
                Platform=["iOS"],
                CreationDate=now - datetime.timedelta(days=1),
                ExpirationDate=now + datetime.timedelta(days=1),
                TeamIdentifier=[TEAM],
                ApplicationIdentifierPrefix=[TEAM],
                ProvisionedDevices=[UDID],
                DeveloperCertificates=[LEAF],
                Entitlements={
                    "com.apple.developer.team-identifier": TEAM,
                    "application-identifier": TEAM + "." + BUNDLE,
                    "get-task-allow": True,
                    "keychain-access-groups": [TEAM + ".*"],
                },
            )
        )
    )
    env = dict(
        PATH=str(tools),
        HOME=str(base),
        TRIAL=str(base),
        BUNDLE=BUNDLE,
        TARGET=UDID,
        LABEL=LABEL,
        CORE=CORE,
        DEVKEY_IOS_ID=BUNDLE,
        DEVKEY_IOS_PROFILE=str(profile),
        DEVKEY_IOS_IDENTITY=LABEL,
        DEVKEY_IOS_UDID=UDID,
        DEVKEY_APPLE_TEAM_ID=TEAM,
    )
    keychain = base / "PRIVATE_TEST_keys with spaces.keychain-db"
    if name in SCREEN:
        env["DEVKEY_SIGNING_SCREEN"] = "1"
    elif name == "chain-sign-large":
        env["DEVKEY_SIGNING_SCREEN"] = "true"  # only the literal 1 enables sampling
    if name.startswith("chain-"):
        keychain.write_bytes(b"fixture")
        keychain.chmod(0o600)
        env["DEVKEY_SIGNING_KEYCHAIN"] = str(keychain)
    if name.startswith("chain-wait-package-desktop-mac-"):
        return check_mac_wait(exe, base, env, name.removeprefix("chain-wait-package-desktop-mac-"))
    if name.startswith("chain-wait-package-desktop-"):
        return check_desktop_wait(exe, base, env, keychain, name.removeprefix("chain-wait-package-desktop-"))
    if name.startswith("chain-wait-package-"):
        return check_packaging_wait(exe, base, env, keychain, name.removeprefix("chain-wait-package-"))
    upgrade = name.startswith("upgrade-")
    if upgrade:
        old, prior_id = previous_build(tmp, base, name)
    proc = subprocess.Popen(
        [exe, old] if upgrade else [exe],
        cwd=base,
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    try:
        early = name in UPGRADE_BLOCKED or name in QUERY_FAILURES or name in SIGN_FAILURES or name in ["chain-initial-lock", "chain-relock", "chain-unknown", "chain-swap", "chain-absent", "simulator", "duplicate", "wrong-leaf", "preassigned-id", "missing-id"]
        assert select.select([proc.stderr], [], [], 15)[0], "test coordinator did not reach prompt"
        # Reading a line with BufferedReader before communicate() can
        # consume later diagnostic lines into Python's private buffer.
        first = b""
        if not early:
            if name == "chain-screen-ok":
                first = proc.stderr.readline()
                assert first.startswith(b"DevKey codesign screen (end): "), first
            first += proc.stderr.readline()
            assert (b"UPGRADE" if upgrade else b"INSTALL") in first, (name, first)
            app = base / "build" / "verify" / "Payload" / "DevKey.app"
            plist = app / "Info.plist"
            info = plistlib.loads(plist.read_bytes())
            marker = info["DevKeyDevelopmentBuildID"]
            assert re.fullmatch(r"[A-F0-9]{8}(-[A-F0-9]{8}){3}", marker)
            if name == "changed-id":
                info["DevKeyDevelopmentBuildID"] = ("B" if marker[0] == "A" else "A") + marker[1:]
                plist.write_bytes(plistlib.dumps(info))
            if name == "changed-app":
                (app / "DevKey").write_bytes(b"changed")
            if name == "changed-embedded":
                (app / "embedded.mobileprovision").write_bytes(b"changed")
            if name == "chain-changed":
                keychain.rename(base / "old")
                keychain.write_bytes(b"fixture")
                keychain.chmod(0o600)
            if name == "changed-profile":
                profile.write_bytes(profile.read_bytes() + b"\n")
        answer = b"" if early else b"NO\n" if name == "cancel" else b"INSTALL\n"
        if upgrade and not early:
            if name == "upgrade-swap":
                (old / "verify/Payload/DevKey.app/DevKey").write_bytes(b"substitute")
            if name == "upgrade-changed":
                (old / "rights").write_bytes(b"PRIVATE_TEST_invalid")
            if name != "upgrade-install":
                answer = ("UPGRADE " + (marker if name == "upgrade-new-id" else prior_id) + "\n").encode()
        out, err = proc.communicate(answer, timeout=15)
        err = first + err
        events = (base / "events").read_text().splitlines() if (base / "events").exists() else []
        lines = [line for line in err.splitlines() if line.startswith(b"DevKey codesign screen")]
        expected_lines = []
        if name == "chain-screen-timeout":
            expected_lines.append(b"DevKey codesign screen (waiting): " + SCREEN[name])
        if name in SCREEN:
            expected_lines.append(b"DevKey codesign screen (end): " + SCREEN[name])
        assert lines == expected_lines, (name, err)
        assert b"483713" not in err and b"483714" not in err
        success = name in ["ok", "chain-ok", "chain-screen-ok", "upgrade-ok", "upgrade-apns"]
        submitted = success or name in ["wrong-receipt", "broken-receipt", "failed-exit"]
        assert events.count("install") == int(submitted), (name, events)
        # A failed subprocess or unrelated early error must not masquerade
        # as refusing the phone swap, cancelled prompt or changed app.
        sequence = [
            "discover",
            "package",
            "sign",
            "verify",
            "verify",
            "recheck",
            "verify",
            "install",
        ]
        expected = {
            **dict.fromkeys(QUERY_FAILURES, 0),
            **dict.fromkeys(UPGRADE_BLOCKED, 0),
            "upgrade-swap": 5, "upgrade-install": 5, "upgrade-new-id": 5,
            "upgrade-changed": 5, "upgrade-phone": 6,
            "chain-absent": 0,
            "chain-initial-lock": 0,
            "chain-unknown": 0,
            "chain-relock": 2,
            "chain-swap": 2,
            **dict.fromkeys(SIGN_FAILURES, 3),
            "chain-changed": 5,
            "simulator": 0,
            "duplicate": 1,
            "wrong-leaf": 5,
            "preassigned-id": 2,
            "missing-id": 5,
            "changed-id": 7,
            "cancel": 5,
            "changed-profile": 5,
            "replaced": 6,
            "disconnect": 6,
            "changed-embedded": 6,
            "changed-app": 7,
        }
        assert events == sequence[: expected.get(name, len(sequence))], (name, events)
        ids = [line for line in out.splitlines() if line.startswith(b"Development build ID: ")]
        if upgrade:
            assert prior_id.encode() not in out + err
            if early:
                assert b"UPGRADE" not in err and not list((base / "build").iterdir())
                assert b"previous private development build" in err or b"Keychain access differs" in err
            if success or name in ("upgrade-phone", "upgrade-swap"):
                assert (base / "prior-checks").read_text().splitlines() == ["--verify","--display","--verify"] * 2
            if name in ("upgrade-install", "upgrade-new-id"):
                assert b"installation cancelled" in err
        if name in ["chain-initial-lock", "chain-relock", "chain-unknown"]:
            assert not (base / "build" / "candidate.ipa").exists()
            message = b"cannot verify selected" if name == "chain-unknown" else b"signing keychain is locked"
            assert message in err
        if name in QUERY_FAILURES:
            assert QUERY_FAILURES[name] in err, (name, err)
            queries = (base / "queries").read_text().splitlines()
            assert queries == (["cms"] if name == "chain-slow-profile" else ["cms", "find-identity"])
            assert not any((base / "build").iterdir())
        if name in SIGN_FAILURES:
            for message in SIGN_FAILURES[name]:
                assert message in err, (name, err)
            assert b"errSecInteractionNotAllowed" not in err
            if name != "chain-locked":
                assert b"requires user interaction" not in err
            assert (base / "queries").read_text().splitlines() == ["cms", "find-identity"]
            assert not (base / "build" / "candidate.ipa").exists()
        if name == "chain-absent":
            assert b"no matching valid signing identity" in err
        if name == "chain-swap":
            assert b"signing keychain changed" in err
        if early:
            assert b"INSTALL" not in err and not ids
        else:
            assert ids == [b"Development build ID: " + marker.encode()]
            assert marker not in seen
            seen.add(marker)
        assert b"panicked" not in err and b"Traceback" not in err
        assert (proc.returncode == 0) == success, (name, err)
        assert (b"Xcode confirmed installation" in out) == success
        assert (b"Install could not be confirmed" in err) == (submitted and not success)
        for hidden in [UDID.encode(), CORE.encode(), b"PRIVATE_TEST_", b"PRIVATE_TEST_PHONE"]:
            assert hidden not in out + err
        assert not list((base / "build").glob("*.json"))
        print(name, "passed", flush=True)
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()


if __name__ == "__main__":
    if not __debug__ or sys.platform != "linux" or os.geteuid() == 0 or len(sys.argv) != 1:
        sys.exit("Run on Linux as a regular user from a trusted DevKey checkout.")
    with tempfile.TemporaryDirectory(prefix="devkey-iphone-") as directory:
        tmp = Path(directory).resolve()
        exe, tools = build(Path(__file__).resolve().parents[1], tmp)
        check_offline_log(exe, tmp)
        check_prebuild(exe, tools, tmp)
        for case in ("ok", "unset", "compile", "swap", "cancel", "timeout", "relock", "failed"):
            check(exe, tools, tmp, "chain-wait-package-" + case, set())
        print("Verified 8 packaging wait cases with no install, no stale app and no signature retries.", flush=True)
        for case in ("desktop-first", "file-first", "unset", "absent", "switch", "lost", "timeout", "cancel",
                     "swap", "relock", "query-pulse", "sign-pulse", "after-sign"):
            check(exe, tools, tmp, "chain-wait-package-desktop-" + case, set())
        print("Verified 13 joint desktop and keychain packaging cases including transient relocks and session changes.", flush=True)
        for case in ("ok", "helper-relock", "helper-file", "helper-pulse", "app-pulse"):
            check(exe, tools, tmp, "chain-wait-package-desktop-mac-" + case, set())
        print("Verified five Mac packaging waits with separate helper and application signature attempts.", flush=True)
        for case in ("desktop-first", "file-first", "conflict", "swap", "new-default", "after-lookup", "after-submit"):
            check(exe, tools, tmp, "chain-wait-package-desktop-default-" + case, set())
        for case in ("ok", "helper-change"):
            check(exe, tools, tmp, "chain-wait-package-desktop-mac-default-" + case, set())
        print("Verified nine default desktop packaging cases with pinned identity, no fallback and no retry.", flush=True)
        check_probe(exe, tmp)
        check_probe(exe, tmp, default=True)
        check_wait_probe(exe, tmp, default=True)
        check_wait_probe(exe, tmp, review=True, default=True)
        check_wait_probe(exe, tmp)
        check_wait_probe(exe, tmp, review=True)
        seen = set()
        cases = [
            "ok",
            "chain-ok",
            "chain-screen-ok",
            *QUERY_FAILURES,
            "chain-initial-lock",
            "chain-unknown",
            "chain-relock",
            *SIGN_FAILURES,
            "chain-swap",
            "chain-absent",
            "chain-changed",
            "cancel",
            "simulator",
            "duplicate",
            "wrong-leaf",
            "preassigned-id",
            "missing-id",
            "changed-id",
            "replaced",
            "disconnect",
            "changed-app",
            "changed-profile",
            "changed-embedded",
            "wrong-receipt",
            "broken-receipt",
            "failed-exit",
            *UPGRADE_BLOCKED,
            "upgrade-ok", "upgrade-apns", "upgrade-install", "upgrade-new-id",
            "upgrade-changed", "upgrade-phone", "upgrade-swap",
        ]
        for case in cases:
            check(exe, tools, tmp, case, seen)
    print(f"Verified {len(cases)} isolated iPhone installation scenarios with synthetic Xcode tools.")
