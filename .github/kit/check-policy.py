"""Cross-check the unpacked Rust CLI without using DevKey's signing or policy libraries."""
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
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
    os.mkfifo(net, 0o600)
    run(ok=False)
    assert net.is_fifo() and set(stage.iterdir()) == {cfg, net}


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0:
        raise SystemExit("Run as an ordinary user with Python assertions enabled.")
    with tempfile.TemporaryDirectory() as directory:
        check((Path(os.environ["CARGO_TARGET_DIR"]) / "debug/devkey").resolve(), Path(directory))
    print("Verified 64 offline system policy combinations, fingerprints, limits and file digests.")
