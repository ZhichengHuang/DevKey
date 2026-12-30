"""Test redacted offline interpretation only. Never create a keychain, sign or use an Apple tool."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile

assert __debug__
binary = Path(sys.argv[1]).resolve(strict=True)
cases = [
    (b"PRIVATE: User interaction is not allowed.\n", "interactionBlocked"),
    (b"PRIVATE: errSecAuthFailed", "authenticationFailed"),
    (b"PRIVATE: errSecUserCanceled", "cancelled"),
    (b"PRIVATE: no identity found", "identityNotFound"),
    (b'Warning: unable to build chain to self-signed root for signer "Apple Development: PRIVATE"\n'
     b"PRIVATE: errSecInternalComponent", "certificateTrust"),
    (b"/PRIVATE/errSecInteractionNotAllowed.app: The timestamp service is not available.", "timestampUnavailable"),
    (b"PRIVATE: resource fork, Finder information, or similar detritus not allowed", "bundleMetadata"),
    (b"PRIVATE: errSecInternalComponent", "internalComponent"),
    (b"PRIVATE: errSecAuthFailed\nPRIVATE: errSecInteractionNotAllowed", "conflicting"),
    (b"PRIVATE: errSecUserCanceled\x00", "unknown"),
    (b"PRIVATE: errSecUserCanceled\n\xff", "unknown"),
    (b"PRIVATE: errSecUserCanceled/other", "unknown"),
    (b"PRIVATE: errSecInteractionNotAllowed\n".ljust(65536), "interactionBlocked"),
]
with tempfile.TemporaryDirectory() as folder:
    home = Path(folder)
    env = dict(HOME=folder, DEVKEY_SIGNING_KEYCHAIN=str(home / "PRIVATE_MISSING"),
               DEVKEY_MAC_IDENTITY="PRIVATE_MAC", DEVKEY_IOS_IDENTITY="PRIVATE_IOS")

    def run(data, *extra):
        result = subprocess.run([binary, "explain-failure", *extra], env=env, cwd=folder, input=data,
                                timeout=5, capture_output=True)
        assert b"PRIVATE" not in result.stdout + result.stderr
        assert not list(home.iterdir())
        return result

    for data, expected in cases:
        result = run(data)
        assert result.returncode == 2 and not result.stderr, expected
        report = json.loads(result.stdout)
        assert isinstance(report["message"], str) and report["message"]
        assert report == dict(diagnostic=expected, message=report["message"],
                              signingTested=False, keychainChecked=False, retryAllowed=False)
    for data, extra in [(b"", []), (cases[-1][0] + b"!", []),
                        (cases[0][0], ["PRIVATE"]), (cases[0][0], ["mac", "PRIVATE"])]:
        result = run(data, *extra)
        assert result.returncode == 1 and not result.stdout
print("Verified offline codesign diagnostics, redaction, bounds and non-success exit for all 17 cases.")

with tempfile.TemporaryDirectory() as folder:
    home = Path(folder)
    env = dict(HOME=folder, DEVKEY_SIGNING_KEYCHAIN=str(home / "PRIVATE_MISSING"),
               DEVKEY_MAC_IDENTITY="PRIVATE_MAC", DEVKEY_IOS_IDENTITY="PRIVATE_IOS")

    def xcode(data, *extra):
        result = subprocess.run([binary, "explain-xcode", *extra], env=env, cwd=folder, input=data,
                                timeout=10, capture_output=True)
        assert b"PRIVATE" not in result.stdout + result.stderr
        assert not list(home.iterdir())
        return result

    def review(data, expected):
        result = xcode(data)
        assert result.returncode == 2 and not result.stderr
        response = json.loads(result.stdout)
        findings = response.pop("findings")
        assert response == dict(screenChecked=False, keychainChecked=False, signingTested=False,
                                retryAllowed=False, resumeAllowed=False)
        assert len(findings) == len(expected)
        for item, (kind, line, count) in zip(findings, expected):
            assert isinstance(item["message"], str) and item["message"]
            assert item == dict(diagnostic=kind, message=item["message"], firstLine=line, occurrences=count)

    command = b"    /usr/bin/codesign --force --sign PRIVATE /PRIVATE/App.app\n"
    failed = b"Command CodeSign failed with a nonzero exit code\n"
    chunk = command + b"PRIVATE: User interaction is not allowed.\n" + failed
    profile = (b"/PRIVATE/A.xcodeproj: error: Provisioning profile \"PRIVATE\" doesn't include the "
               b"PRIVATE entitlement. (in target 'PRIVATE' from project 'PRIVATE')\n")
    review(chunk + profile + chunk, [("interactionBlocked", 3, 2), ("entitlements", 4, 1)])
    review(chunk + command + b"PRIVATE: errSecInternalComponent\n" + failed,
           [("interactionBlocked", 3, 1), ("internalComponent", 6, 1)])
    review(command + b"PRIVATE: errSecUserCanceled\nCompileC PRIVATE\n" + failed, [("codeSignFailed", 4, 1)])
    review(b"PRIVATE: errSecInteractionNotAllowed\n", [])
    limit = 16 * 1024 * 1024
    review(chunk.ljust(limit), [("interactionBlocked", 3, 1)])
    for invalid in [b"", b" \t\r\n", chunk.ljust(limit + 1), chunk + b"\xff", chunk + b"\x1b[1m"]:
        result = xcode(invalid)
        assert result.returncode == 1 and not result.stdout
    result = xcode(chunk, "PRIVATE")
    assert result.returncode == 1 and not result.stdout
print("Verified offline Xcode log classification, bounded input, redaction and refusal of automatic retry.")
