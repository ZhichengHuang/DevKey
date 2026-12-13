"""Exercise the packaged offline update review without administrator access."""
from base64 import b64encode
from hashlib import sha256
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import uuid


def check(helper, root):
    point = runpy.run_path(str(Path(__file__).resolve().parents[1] /
                              ".github/kit/check-policy.py"))["public_point"]
    base = dict(mac=str(uuid.uuid4()), project="Lab", uid=os.geteuid(),
                reader=b64encode(point()).decode(), approver=b64encode(point()).decode())
    old = root / "previous"
    old.mkdir(mode=0o700)
    config = old / "config.json"
    network = old / "network.json"
    packet = root / "new.policy"
    full = [dict(kind="vpn", uuid=str(uuid.uuid4())), dict(kind="dns", service="Wi-Fi")]
    full.extend(dict(kind=kind, port=1080, service="USB LAN") for kind in ("socks", "http", "https"))
    replaced = [dict(kind="vpn", uuid=str(uuid.uuid4())), dict(kind="dns", service="USB LAN")]
    replaced.extend(dict(kind=kind, port=8888, service="USB LAN") for kind in ("socks", "http", "https"))
    versions = [None, [], full, full[::-1], replaced, *[[x] for x in full]]

    def digest(value):
        return sha256(value).hexdigest() if value is not None else "none"

    def encode(value):
        return json.dumps(value).encode() if value is not None else None

    def write(path, content):
        if content is None:
            path.unlink(missing_ok=True)
        else:
            path.write_bytes(content)
            path.chmod(0o600)

    def snapshot():
        return {str(f.relative_to(root)): (f.stat().st_mode, f.read_bytes())
                for f in root.rglob("*") if f.is_file()}

    def invoke(args, ok=True):
        before = snapshot()
        with packet.open("rb") as source:
            result = subprocess.run([helper, "review-network-update", *args], cwd=old, env={},
                                    stdin=source, capture_output=True, timeout=8)
        assert before == snapshot()
        assert result.returncode == (0 if ok else 1)
        for token in (base["reader"], base["approver"], str(root), "CANARY"):
            assert token.encode() not in result.stdout + result.stderr
        if not ok:
            assert not result.stdout
            return
        assert not result.stderr
        return json.loads(result.stdout)

    def scope(rows, service):
        expected = set()
        if service != "network-only":
            expected.add(("service.restart", service))
        for entry in rows or []:
            kind = entry["kind"]
            if kind == "vpn":
                target = entry["uuid"]
            else:
                target = entry["service"] + "|127.0.0.1"
                if kind != "dns":
                    target += ":" + str(entry["port"])
            expected.add(("network." + kind, "system|" + target + "|300s"))
        return expected

    def bundle(c, n):
        return b"DevKeyPolicy/1\n" + len(c).to_bytes(4, "big") + c + (n or b"")

    passed = blocked = 0
    for service in ("network-only", "devkey.test.sandbox"):
        cfg = encode(dict(base, service=service))
        write(config, cfg)
        for left in versions:
            write(network, encode(left))
            for right in versions:
                data = encode(right)
                write(packet, bundle(cfg, data))
                args = [str(base["uid"]), digest(cfg), digest(encode(left)), digest(data)]
                if left == right:
                    invoke(args, False)
                    blocked += 1
                    continue
                report = invoke(args)
                assert report["offline"] is True and report["scope"] == "networkPolicyUpdate"
                assert [str(report[k]) for k in ["uid", "configSha256", "previousNetworkSha256", "nextNetworkSha256"]] == args
                a, b = scope(left, service), scope(right, service)
                for key, expected in [("added", b - a), ("removed", a - b), ("unchanged", a & b)]:
                    rows = report[key]
                    assert len(rows) == len(expected)
                    assert {(r["operation"], r["resource"]) for r in rows} == expected
                    assert all(r["held"] is False and r["temporaryUses"] == 0 for r in rows)
                passed += 1
        write(network, encode(full))
        for change in [dict(mac=str(uuid.uuid4())), dict(project="CANARY"),
                       dict(reader=b64encode(point()).decode()), dict(approver=b64encode(point()).decode()),
                       dict(service="devkey.test.other")]:
            candidate = encode(dict(base, service=service) | change)
            write(packet, bundle(candidate, encode(replaced)))
            # Even a fully self-consistent new package cannot replace config.json.
            invoke([str(base["uid"]), digest(candidate), digest(encode(full)), digest(encode(replaced))], False)
            blocked += 1
    assert passed == 180 and blocked == 30


if __name__ == "__main__":
    if os.geteuid() == 0 or not __debug__ or len(sys.argv) != 2:
        sys.exit("Run as a regular user with the path to a trusted helper.")
    with tempfile.TemporaryDirectory() as folder:
        check(Path(sys.argv[1]).resolve(strict=True), Path(folder))
    print("Verified 180 offline network policy deltas, 20 unchanged refusals and 10 identity refusals.")
