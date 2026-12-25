"""Cross-check the unpacked Rust CLI without using DevKey's signing or policy libraries."""
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import uuid


def public_point():
    private = subprocess.check_output([
        "openssl", "genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256"
    ])
    der = subprocess.check_output(["openssl", "pkey", "-pubout", "-outform", "DER"], input=private)
    assert der[-65] == 4
    return der[-65:]


def fingerprint(reader, approver):
    digest = hashlib.sha256(b"devkey.phone.pair.v1\0" + reader + approver).hexdigest()
    return "-".join(digest[i:i + 8] for i in range(0, 32, 8))


def check(helper, stage):
    reader, approver = public_point(), public_point()
    config = {
        "uid": os.geteuid(), "mac": str(uuid.uuid4()), "project": "Example",
        "reader": base64.b64encode(reader).decode(),
        "approver": base64.b64encode(approver).decode(),
    }
    vpn = str(uuid.uuid4())
    targets = [
        ({"kind": "dns", "service": "Wi-Fi"}, "Wi-Fi|127.0.0.1"),
        ({"kind": "vpn", "uuid": vpn}, vpn),
    ]
    for kind, port in [("http", 1024), ("https", 65535), ("socks", 1080)]:
        targets.append(({"kind": kind, "service": "USB LAN", "port": port}, f"USB LAN|127.0.0.1:{port}"))

    def run(ok=True):
        result = subprocess.run(
            [helper, "review-policy"], env={}, cwd=stage, stdin=subprocess.DEVNULL,
            capture_output=True, timeout=5,
        )
        if not ok:
            assert result.returncode == 1 and not result.stdout and b"CANARY" not in result.stderr
            return
        assert result.returncode == 0 and not result.stderr
        assert all(config[key].encode() not in result.stdout for key in ("reader", "approver"))
        report = json.loads(result.stdout)
        assert report["scope"] == "systemCandidate" and report["offline"] is True
        assert all(report[key] == config[key] for key in ("uid", "project", "mac"))
        return report

    def write(path, data):
        path.write_bytes(data)
        path.chmod(0o600)

    def hashes():
        return {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in stage.iterdir()}

    cfg, net = stage / "config.json", stage / "network.json"

    def roundtrip(report):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "DevKey.policy"
            with path.open("xb") as out:
                path.chmod(0o600)
                subprocess.run([helper, "pack-policy"], stdout=out, cwd=stage, env={},
                               stdin=subprocess.DEVNULL, timeout=5, check=True)
            raw = cfg.read_bytes()
            expected = b"DevKeyPolicy/1\n" + len(raw).to_bytes(4, "big") + raw
            if net.exists():
                expected += net.read_bytes()
            assert path.read_bytes() == expected
            assert path.stat().st_mode & 0o7777 == 0o600
            digests = hashes()
            args = [helper, "verify-policy", str(os.geteuid()), digests[cfg.name],
                    digests.get(net.name, "none")]
            with path.open("rb") as inp:
                result = subprocess.run(args, env={}, stdin=inp, capture_output=True,
                                        cwd=directory, timeout=5, check=True)
            assert not result.stderr and json.loads(result.stdout) == report
            assert hashes() == digests and path.read_bytes() == expected
            assert list(Path(directory).iterdir()) == [path]

            # Independently compare the desktop folder shape, separate stage
            # bytes and typed summary, including the no-network variant.
            original = Path(directory) / "stage"
            original.mkdir(mode=0o700)
            for source in stage.iterdir():
                write(original / source.name, source.read_bytes())
            check_args = [helper, "review-handoff", str(os.geteuid())]
            check = subprocess.run(check_args, env={}, stdin=subprocess.DEVNULL, cwd=directory,
                                   capture_output=True, timeout=5, check=True)
            assert not check.stderr
            incoming = json.loads(raw)
            assert json.loads(check.stdout) == dict(
                service=incoming["service"], observations=None,
                candidate=dict(version=1, uid=os.geteuid(), mac=incoming["mac"],
                               project=incoming["project"], phoneId=report["phoneId"],
                               configSha256=digests[cfg.name], networkSha256=digests.get(net.name, "none"),
                               targets=json.loads(net.read_bytes()) if net.exists() else []))
            assert path.read_bytes() == expected and hashes() == digests
            write(original / cfg.name, raw + b" ")
            mismatch = subprocess.run(check_args, env={}, stdin=subprocess.DEVNULL, cwd=directory,
                                      capture_output=True, timeout=5)
            assert mismatch.returncode == 1 and not mismatch.stdout
            assert not any(incoming[k].encode() in mismatch.stderr for k in ("reader", "approver", "mac"))
            assert path.read_bytes() == expected and (original / cfg.name).read_bytes() == raw + b" "

    if sys.platform == "darwin":
        # Exercise the real Mac-only candidate generator under the CI user.
        # This prints a candidate to stdout. Never request an installation.
        keys = config["reader"] + "." + config["approver"]
        candidate = subprocess.run([helper, "--system", "init", "Example", keys],
                                   env={}, cwd=stage, stdin=subprocess.DEVNULL,
                                   capture_output=True, timeout=5)
        assert candidate.returncode == 0 and not candidate.stderr
        saved = json.loads(candidate.stdout)
        assert saved["service"] == "network-only" and saved["uid"] == os.geteuid()
        config["mac"] = saved["mac"]
        write(cfg, candidate.stdout)
        report = run()
        assert report["phoneId"] == fingerprint(reader, approver)
        assert report["capabilities"] == [] and report["sha256"] == hashes()
        roundtrip(report)
        # Only on a disposable hosted runner. No service enumeration, changes
        # or output of raw settings. Keep local package verification offline.
        if os.environ.get("DEVKEY_CI_HOST") == "github-hosted":
            for service in ("Ethernet", "Wi-Fi", "Thunderbolt Bridge"):
                def automatic():
                    read = subprocess.run(["/usr/sbin/networksetup", "-getdnsservers", service],
                                          env={"LC_ALL": "C"}, capture_output=True, timeout=5)
                    expected = f"There aren't any DNS Servers set on {service}.".encode()
                    return read.returncode == 0 and read.stdout.strip() == expected

                if not automatic():
                    continue
                command = [helper, "draft-network", "dns", service]
                result = subprocess.run(command, cwd=stage, env={}, capture_output=True,
                                        stdin=subprocess.DEVNULL, timeout=6, check=True)
                assert not result.stderr
                report = run()
                assert json.loads(result.stdout) == dict(scope="networkDraft", installed=False,
                                                        candidate=report)
                assert json.loads(net.read_bytes()) == [dict(kind="dns", service=service)]
                assert report["sha256"] == hashes() and cfg.read_bytes() == candidate.stdout
                roundtrip(report)
                retry = subprocess.run(command, cwd=stage, env={}, capture_output=True,
                                       stdin=subprocess.DEVNULL, timeout=6)
                assert retry.returncode == 1 and not retry.stdout and hashes() == report["sha256"]
                assert automatic()
                net.unlink()
                print("Verified read-only automatic DNS draft, review, transfer and no overwrite on macOS.")
                break
            else:
                print("No compatible automatic DNS service on hosted Mac. Live draft check skipped.")
        write(net, b'[{"kind":"https","service":"Wi-Fi","port":8080}]\n')
        report = run()
        assert len(report["capabilities"]) == 1
        assert report["capabilities"][0]["resource"] == "system|Wi-Fi|127.0.0.1:8080|300s"
        roundtrip(report)
        print("Verified macOS system init and private transfer with and without an HTTPS target.")

    def compare_script(original, expected):
        # Fixed, inert input bytes. The only child is the helper under test.
        cases = [
            ("service.restart", "launchctl kickstart -k system/devkey.test.build", "sameTarget"),
            ("network.dns", "networksetup -setdnsservers Wi-Fi 127.0.0.1", "sameTarget"),
            ("network.vpn", f"scutil --nc start {vpn}", "sameTarget"),
            ("network.http", "networksetup -setwebproxystate 'USB LAN' on", "serviceOnly"),
            ("network.https", "networksetup -setsecurewebproxystate 'USB LAN' on", "serviceOnly"),
            ("network.socks", "networksetup -setsocksfirewallproxystate 'USB LAN' on", "serviceOnly"),
        ]
        data = "".join("sudo " + command + " # CANARY\n" for _, command, _ in cases)
        enabled = {entry[0] for entry in expected}
        result = subprocess.run(
            [helper, "review-script", "--reviewed", original[cfg.name], original[net.name]],
            cwd=stage, input=data.encode(), env={}, capture_output=True, timeout=5, check=True)
        assert not result.stderr
        assert json.loads(result.stdout) == dict(
            version=1, scope="scriptReview", offline=True, policyCompared=True,
            approvalGranted=False, executionAllowed=False, literalAnalysisLimited=False,
            findings=[dict(line=i, sudo=True, kind="candidate", operation=op,
                           comparison=match if op in enabled else "noMatch")
                      for i, (op, _, match) in enumerate(cases, 1)])
        assert hashes() == original

    for mask in range(64):
        restart = bool(mask & 32)
        config["service"] = "devkey.test.build" if restart else "network-only"
        chosen = [pair for i, pair in enumerate(targets) if mask & (1 << i)]
        write(cfg, json.dumps(config).encode())
        write(net, json.dumps([target for target, _ in chosen]).encode())
        expected = []
        if restart:
            expected.append(("service.restart", config["service"], "serviceRestart", "session", 10, 1800))
        for target, resource in chosen:
            expected.append(("network." + target["kind"], f"system|{resource}|300s",
                             "networkChange", "network-rounds", 3, 300))

        original = hashes()
        report = run()
        assert report["phoneId"] == fingerprint(reader, approver)
        assert original == report["sha256"] == hashes()
        roundtrip(report)
        compare_script(original, expected)
        assert len(report["capabilities"]) == len(expected)
        for item, (op, resource, effect, action, uses, seconds) in zip(report["capabilities"], expected):
            assert (item["operation"], item["resource"], item["effect"]) == (op, resource, effect)
            assert item["held"] is False and item["temporaryUses"] == 0
            assert item["policy"]["options"] == [
                {"action": "once", "maxUses": 1, "validSeconds": 60},
                {"action": action, "maxUses": uses, "validSeconds": seconds},
            ]

    config["reader"], config["approver"] = config["approver"], config["reader"]
    write(cfg, json.dumps(config).encode())
    assert run()["phoneId"] == fingerprint(approver, reader) != fingerprint(reader, approver)
    for path in (cfg, net):
        data = path.read_bytes()
        write(path, data.ljust(16384, b" "))
        run()
        write(path, data.ljust(16385, b" "))
        run(ok=False)
        write(path, data)
    for bad in [b'[{"kind":"dns","service":"Wi-Fi","service":"CANARY"}]',
                b'[{"kind":"http","service":"Wi-Fi","port":65536}]', b"[]CANARY"]:
        write(net, bad)
        run(ok=False)
    net.unlink()
    roundtrip(run())
    os.mkfifo(net, 0o600)
    run(ok=False)
    assert net.is_fifo() and set(stage.iterdir()) == {cfg, net}


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0:
        raise SystemExit("Run as an ordinary user with Python assertions enabled.")
    with tempfile.TemporaryDirectory() as directory:
        check((Path(os.environ["CARGO_TARGET_DIR"]) / "debug/devkey").resolve(), Path(directory))
    print("Verified 64 offline system policy combinations, fingerprints, limits and file digests.")
    print("Verified 65 private policy transfers including absent versus empty network policy.")
    print("Verified 65 desktop handoffs and refusal after original configuration drift.")
    print("Verified 384 offline script comparisons across 64 candidate policies.")
