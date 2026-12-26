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
