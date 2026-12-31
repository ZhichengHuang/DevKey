"""Synthetic tool responses for the offline Linux installation test only."""

from pathlib import Path
import os
import sys
import plistlib
import json
import shutil
import hashlib
import time

base = Path(os.environ["TRIAL"])
case = base.name
exe = Path(sys.argv[0]).name
args = sys.argv[1:]
expected = os.environ["TARGET"]
bundle = os.environ["BUNDLE"]
core = os.environ["CORE"]
name = os.environ["LABEL"]
leaf = b"public fixture, not a signing certificate"
chain = base / "PRIVATE_TEST_keys with spaces.keychain-db"
selected = case.startswith("chain-")
package_wait = case.startswith("chain-wait-package-")


def desktop_pulse():
    (base / "during-tool").touch()
    deadline = time.monotonic() + 2
    while not (base / "saw-transient").exists() and time.monotonic() < deadline:
        time.sleep(0.01)
    (base / "during-tool").unlink()
    time.sleep(0.35)


def event(tag):
    with open(base / "events", "a") as log:
        print(tag, file=log)


if exe == "security":
    assert not any(k.startswith("DEVKEY_") for k in os.environ)
    assert sys.stdin.buffer.read(1) == b""
    with open(base / "queries", "a") as log:
        print(args[0], file=log)
    if args[0] == "cms":
        assert args[-1] == str(base / "stub.mobileprovision")
        sys.stdout.buffer.write((base / "stub.mobileprovision").read_bytes())
        if case == "chain-slow-profile":
            sys.stdout.flush()
            os.close(1)
            time.sleep(30)
    else:
        assert case not in ("chain-initial-lock", "chain-unknown")
        assert args == ["find-identity", "-v", "-p", "codesigning"] + ([str(chain)] if selected else [])
        if case == "chain-absent":
            sys.exit(0)
        print("  1) " + hashlib.sha1(leaf).hexdigest() + ' "' + name + '"')
        if case == "chain-wait-package-desktop-default-after-lookup":
            (base / "changed").touch()
        if case == "chain-wait-package-desktop-query-pulse":
            desktop_pulse()
        if case == "chain-query-transient":
            # Hold the synthetic lock only until a live observer sees it.
            (base / "locked").touch()
            deadline = time.monotonic() + 2
            while not (base / "sampled-lock").exists() and time.monotonic() < deadline:
                time.sleep(0.01)
            (base / "locked").unlink()
        if case in ("chain-query-lock", "chain-failed-lock"):
            (base / "locked").touch()
        if case in ("chain-blocked", "chain-failed-lock", "chain-wait-blocked"):
            # Even a valid-looking listing with exit 0 must not drive signing.
            print("PRIVATE_TEST " + name, file=sys.stderr)
            print("security: SecIdentitySearchCopyNext: User interaction is not allowed.", file=sys.stderr)
            sys.exit(1 if case == "chain-failed-lock" else 0)
        if case == "chain-cancelled":
            print("security: SecItemCopyMatching: errSecUserCanceled", file=sys.stderr)
            sys.exit(1)
        if case == "chain-large-diagnostic":
            print("PRIVATE_TEST" * 13000, file=sys.stderr)
        if case == "chain-diagnostic-path":
            print("security: /PRIVATE_TEST/User interaction is not allowed.", file=sys.stderr)
            sys.exit(1)
        if case == "chain-slow-identity":
            sys.stdout.flush()
            time.sleep(30)
        if case == "chain-large-identity":
            print("X" * 1048576)
        if case == "chain-duplicate-identity":
            print("X" * 100000)
            print('  2) ' + hashlib.sha1(leaf).hexdigest() + ' "' + name + '"')
elif exe == "nsh":
    if case.startswith("prebuild-") or package_wait:
        assert sys.stdin.buffer.read(1) == b""
        assert not any(k.startswith("DEVKEY_") for k in os.environ)
        if args == ["--version"]:
            event("version")
            print("nsh 0.8.0" if case == "prebuild-bad-version" else "nsh 0.9.0")
            sys.exit(0)
    assert len(args) == 7 and args[:-1] == ["package", "--target", "ios", "--id", bundle, "--out"]
    assert not any(
        k in os.environ
        for k in [
            "DEVKEY_SIGNING_KEYCHAIN",
            "DEVKEY_IOS_IDENTITY",
            "DEVKEY_IOS_PROFILE",
            "DEVKEY_APPLE_TEAM_ID",
            "DEVKEY_IOS_UDID",
        ]
    )
    event("package")
    if case == "chain-wait-package-desktop-relock" and (base / "queries").exists():
        (base / "desktop").unlink()
    if case == "chain-wait-package-relock" and (base / "queries").exists():
        (base / "release").unlink()
    if case == "chain-swap":
        chain.rename(base / "old")
        chain.write_bytes(b"fixture")
        chain.chmod(0o600)
    app = Path(args[-1]) / "DevKey.app"
    app.mkdir()
    (app / "DevKey").write_bytes(b"synthetic-devkey")
    info = dict(
        CFBundleSupportedPlatforms=["iPhoneOS"],
        CFBundleIdentifier=bundle,
        CFBundleExecutable="DevKey",
        CFBundlePackageType="APPL",
        NSFaceIDUsageDescription="test",
        CFBundleURLTypes=[dict(CFBundleURLSchemes=["devkey-pair"], CFBundleURLName=bundle)],
    )
    if case in ("prebuild-compile-error", "chain-wait-package-compile"):
        sys.exit(7)
    if case == "prebuild-embedded":
        (app / "embedded.mobileprovision").write_bytes(b"fixture")
    if case in ("preassigned-id","prebuild-stamped"):
        info["DevKeyDevelopmentBuildID"] = "PRIVATE_TEST_PREASSIGNED"
    (app / "Info.plist").write_bytes(plistlib.dumps(info))
elif exe == "lipo":
    assert args[-2:] == ["-verify_arch", "arm64"]
    if case.startswith("prebuild-") or package_wait:
        assert not any(k.startswith("DEVKEY_") for k in os.environ)
        event("arch")
        if case == "prebuild-bad-arch":
            sys.exit(1)
elif exe == "codesign":
    if args[-1] == str(base / "previous/verify/Payload/DevKey.app"):
        assert not any(k.startswith("DEVKEY_") for k in os.environ)
        assert sys.stdin.buffer.read(1) == b""
        if args[0] == "--verify":
            assert args[:-1] == ["--verify", "--deep", "--strict",
                f'-R=anchor apple generic and identifier "{bundle}" and certificate leaf[subject.OU] = "TEAM000001"']
            if case == "upgrade-signature":
                sys.exit("PRIVATE_TEST_signature")
        else:
            assert args[:-1] == ["--display", "--entitlements", "-", "--xml"]
            sys.stdout.buffer.write((base / "previous/rights").read_bytes())
        with (base / "prior-checks").open("a") as log:
            print(args[0], file=log)
    elif args[0] == "--force":
        assert args[:3] == ["--force", "--sign", hashlib.sha1(leaf).hexdigest().upper()]
        if case.startswith("chain-wait-package-desktop-mac-"):
            assert not any(k.startswith("DEVKEY_") for k in os.environ)
            assert sys.stdin.buffer.read(1) == b""
            app = base / "build/DevKey.app"
            file = Path(args[-1])
            helper = file == app / "Contents/Helpers/devkey"
            assert helper or file == app
            identifier = ["--identifier", "dev.devkey.helper"] if helper else []
            assert args[3:-1] == ["--keychain", str(chain), *identifier, "--options", "runtime", "--timestamp"]
            tag = "helper" if helper else "app"
            event(tag)
            if case.endswith(tag + "-pulse"):
                desktop_pulse()
            if helper and case.endswith("helper-relock"):
                (base / "desktop").unlink()
            if helper and case.endswith("default-helper-change"):
                (base / "changed").touch()
            if helper and case.endswith("helper-file"):
                (base / "release").unlink()
            sys.exit(0)
        assert args[3:-2] == (["--keychain", str(chain)] if selected else []) + [
            "--generate-entitlement-der", "--entitlements"
        ]
        info = plistlib.loads((Path(args[-1]) / "Info.plist").read_bytes())
        assert "DevKeyDevelopmentBuildID" in info
        event("sign")
        if case == "chain-wait-package-desktop-default-after-submit":
            (base / "changed").touch()
        if case == "chain-wait-package-desktop-after-sign":
            (base / "desktop").unlink()
        if case == "chain-wait-package-desktop-sign-pulse":
            desktop_pulse()
        if case == "chain-wait-package-failed":
            sys.exit("PRIVATE_TEST_path: errSecAuthFailed")
        assert not any(k.startswith("DEVKEY_") for k in os.environ)
        if case.startswith("chain-screen-"):
            if case == "chain-screen-timeout":
                time.sleep(30)
                raise AssertionError("signer should have timed out")
            last = {"cycle": 3, "switch": 1, "busy": 0, "ok": 1}[case.removeprefix("chain-screen-")]
            deadline = time.monotonic() + 5
            while not (base / f"sample-{last}").exists():
                assert time.monotonic() < deadline
                time.sleep(0.02)
            time.sleep(0.15)
            if case != "chain-screen-ok":
                sys.exit("PRIVATE_TEST_path: errSecInternalComponent")
        if case == "chain-locked":
            sys.exit("PRIVATE_TEST_keys: errSecInteractionNotAllowed")
        if case == "chain-sign-relock":
            (base / "locked").touch()
            sys.exit("PRIVATE_TEST_path: errSecInternalComponent")
        if case == "chain-sign-unknown":
            (base / "lost").touch()
            sys.exit("PRIVATE_TEST_path: errSecUserCanceled")
        if case == "chain-sign-swap":
            chain.rename(base / "original")
            chain.write_bytes(b"replacement")
            chain.chmod(0o600)
            sys.exit("PRIVATE_TEST_path: errSecAuthFailed")
        if case == "chain-sign-path":
            sys.exit("/PRIVATE_TEST_path/errSecInteractionNotAllowed.app: The timestamp service is not available.")
        if case == "chain-sign-large":
            print("PRIVATE_TEST_path: errSecInteractionNotAllowed", file=sys.stderr)
            sys.exit("PRIVATE_TEST_" * 6000)
    elif "--extract-certificates" in args:
        Path("codesign0").write_bytes(b"other" if case == "wrong-leaf" else leaf)
    elif "--entitlements" in args:
        sys.stdout.buffer.write((base / "build" / "DevKey.entitlements").read_bytes())
    else:
        assert args[:3] == ["--verify", "--deep", "--strict"]
        event("verify")
elif exe == "ditto":
    if args[0] == "-c":
        Path(args[-1]).write_bytes(b"fake-archive")
    else:
        assert args[0] == "-x"
        shutil.copytree(base / "build" / "Payload", Path(args[-1]) / "Payload")
        if case == "missing-id":
            path = Path(args[-1]) / "Payload" / "DevKey.app" / "Info.plist"
            info = plistlib.loads(path.read_bytes())
            del info["DevKeyDevelopmentBuildID"]
            path.write_bytes(plistlib.dumps(info))
elif exe == "xcrun":
    assert not any(k.startswith("DEVKEY_") for k in os.environ)
    if args[0] == "xcdevice":
        print(
            json.dumps(
                [
                    dict(
                        identifier=expected,
                        available=True,
                        simulator=case == "simulator",
                        platform="com.apple.platform.iphoneos",
                        modelCode="iPhone16,2",
                    )
                ]
            )
        )
        sys.exit(0)
    assert args[0] == "devicectl" and args[-2] == "--json-output"
    if args[1:3] == ["list", "devices"]:
        after = (base / "build" / "DevKey.ipa").exists()
        event("recheck" if after else "discover")
        phone = dict(
            identifier=core,
            hardwareProperties=dict(udid=expected),
            deviceProperties=dict(name="PRIVATE_TEST_PHONE"),
            connectionProperties=dict(pairingState="paired"),
        )
        if after and case in ["replaced", "upgrade-phone"]:
            phone["identifier"] = "01020304-df01-4e17-94e3-000123456780"
        result = dict(
            devices=(
                [phone, phone]
                if case == "duplicate"
                else []
                if after and case == "disconnect"
                else [phone]
            )
        )
    else:
        event("install")
        app = base / "build" / "verify" / "Payload" / "DevKey.app"
        assert args[1:-2] == [
            "device",
            "install",
            "app",
            "--device",
            core,
            "--timeout",
            "120",
            str(app),
        ]
        assert (app / "DevKey").read_bytes() == b"synthetic-devkey"
        result = dict(
            installedApplications=[dict(bundleID="wrong" if case == "wrong-receipt" else bundle)]
        )
    Path(args[-1]).write_text(json.dumps(dict(info=dict(outcome="success"), result=result)))
    if args[1] == "device" and case == "failed-exit":
        print("PRIVATE_TEST_FAILURE", file=sys.stderr)
        sys.exit(1)
    if args[1] == "device" and case == "broken-receipt":
        Path(args[-1]).write_text("PRIVATE_TEST_FAILURE")
else:
    raise ValueError("unexpected executable")
