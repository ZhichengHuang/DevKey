"""Use only throwaway identities, a local CLI and a private directory."""
import base64
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import select
import sqlite3
import time
import subprocess
import tempfile


def verify_plan(helper, home, registration, keys, phone_id, provider):
    planner = helper.with_name("devkey-catalog")
    source = Path(__file__).resolve().parents[2]
    with sqlite3.connect(":memory:") as db:
        db.executescript((source / "edge/migrations/0001_phone.sql").read_text())
        target = json.loads(registration)
        binding = target["binding"]
        args = [target["host"], "demo", provider, binding, phone_id]
        if provider == "asc":
            args[3:3] = ["1234567890", "org.example.DevKey"]
        payload = registration + keys.encode() + b"\n"

        def plan(action, params=args, raw=payload, ok=True):
            result = subprocess.run([planner, action, *params], input=raw, capture_output=True,
                                    env={}, cwd=home, timeout=5)
            if ok:
                assert not result.returncode and not result.stderr
                assert result.stdout.count(b";") == 1 and result.stdout.count(b"\n") == 1
                return result.stdout.decode()
            assert result.returncode == 1 and not result.stdout
            for secret in [binding, phone_id, target["approver"], "CANARY"]:
                assert secret.encode() not in result.stderr

        edits = ["other.example.com", "prod", "unknown", "0" * 64, "wrong"]
        if provider == "asc":
            edits[3:3] = ["1234567891", "org.example.Other"]
        for index, bad in enumerate(edits):
            edited = args.copy()
            edited[index] = bad
            plan("enable", edited, ok=False)
        for raw in [registration, payload + b"extra", payload.ljust(2049, b" "),
                    registration + ".".join(reversed(keys.split("."))).encode(),
                    payload.replace(b'{"', b'{"extra":"CANARY","', 1),
                    payload.replace(b'{"', b'{"approver":"CANARY","', 1),
                    payload.replace(b"/v1/apps" if provider == "asc" else b"/v1/models", b"/v1/other"),
                    payload.replace(binding.encode(), b"' OR 1=1 --")]:
            plan("stage", raw=raw, ok=False)
        plan("execute", ok=False)
        stage, enable, retire = (plan(op) for op in ("stage", "enable", "retire"))
        changed = lambda sql: db.execute(sql).rowcount
        assert changed(enable) == 0
        assert changed(stage) == 1 and changed(stage) == 0
        assert db.execute("SELECT * FROM phone_access").fetchone() == (
            binding, target["approver"], target["resource"], 0)
        assert changed(enable) == 1 and changed(enable) == 0
        db.execute("INSERT INTO phone_used VALUES (?,?)", ("a"*36, 123))
        assert changed(retire) == 1 and changed(retire) == 0
        assert changed(stage) == changed(enable) == 0
        assert db.execute("SELECT enabled,resource FROM phone_access").fetchone() == (0, "retired")
        assert db.execute("SELECT COUNT(*) FROM phone_used").fetchone() == (1,)


def check(helper, home):
    def run(*args, ok=True):
        result = subprocess.run([helper, *args], env={"HOME": str(home)}, cwd=home,
                                stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
        if ok:
            assert result.returncode == 0 and not result.stderr
        else:
            assert result.returncode == 1 and not result.stdout
        return result.stdout

    def write(path, data):
        path.write_text(json.dumps(data))
        path.chmod(0o600)

    point = runpy.run_path(str(Path(__file__).with_name("check-policy.py")))["public_point"]
    reader, approver = point(), point()
    keys = ".".join(base64.b64encode(key).decode() for key in [reader, approver])
    run("init", "Example", keys)
    root = home / ".devkey"
    config = json.loads((root / "config.json").read_bytes())
    material = f"devkey.catalog.binding.v1\n{config['mac']}\n{os.geteuid()}\nExample"
    binding = hashlib.sha256(material.encode()).hexdigest()
    path = root / "model-catalog.json"
    host = "catalog.example.com"
    policy = dict(environment="demo", providers=["openai"], allowExternalRead=True)
    run("catalog-binding", ok=False)
    write(path, policy)
    run("catalog-binding", ok=False)
    for value in [None, "", "https://" + host, host + "/", host + ":443"]:
        write(path, dict(policy, phoneGateway=value))
        run("catalog-binding", ok=False)
    policy["phoneGateway"] = host
    write(path, dict(policy, providers=["openai", "anthropic"]))
    run("catalog-binding", ok=False)
    for provider in ("openai", "anthropic"):
        write(path, dict(policy, providers=[provider]))
        registration = run("catalog-binding")
        fingerprint = runpy.run_path(str(Path(__file__).with_name("check-policy.py")))["fingerprint"]
        verify_plan(helper, home, registration, keys, fingerprint(reader, approver), provider)
        assert json.loads(registration) == {
            "host": host, "binding": binding, "approver": base64.b64encode(approver).decode(),
            "resource": f"cloud-v1|demo|{provider}|{host}|POST|/v1/phone-models|GET|https://api.{provider}.com/v1/models|60s"
        }
    app = dict(appId="1234567890", bundleId="org.example.DevKey")
    asc = dict(policy, providers=[], asc=app, phoneGateway="asc-phone.example.com")
    for changes in [dict(asc=None), dict(asc=dict(app, appId="0")), dict(asc=dict(app, bundleId="a.*")),
                    dict(asc=dict(app, path="/v1/users")), dict(providers=["openai"]), dict(phoneGateway=None)]:
        write(path, dict(asc, **changes))
        run("catalog-binding", ok=False)
    write(path, asc)
    registration = run("catalog-binding")
    verify_plan(helper, home, registration, keys, fingerprint(reader, approver), "asc")
    # Exercise the actual service socket and bound MCP without a signing
    # key, provider credential or any approved outbound call.
    last_pin = None
    for current in [policy, dict(policy, phoneGateway="other.example.com"), asc,
                    dict(asc, asc=dict(app, bundleId="org.example.Other")),
                    dict(asc, asc=dict(app, appId="1234567891"))]:
        is_asc = "asc" in current
        write(path, current)
        registration = json.loads(run("catalog-binding"))
        env = {"HOME": str(home)}
        daemon = subprocess.Popen([helper, "serve"], cwd=home, env=env, stdin=subprocess.DEVNULL,
                                  stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            deadline = time.monotonic() + 10
            while True:
                assert daemon.poll() is None and time.monotonic() < deadline
                startup = subprocess.run([helper, "codex-config"], cwd=home, env=env,
                                         stdin=subprocess.DEVNULL, capture_output=True, timeout=10)
                if startup.returncode == 0:
                    break
                time.sleep(0.05)
            pin = re.search(rb'"mcp-bound", "([0-9a-f]{64})"', startup.stdout).group(1).decode()
            run("catalog-binding", ok=False)
            if last_pin:
                assert last_pin != pin
                run("mcp-bound", last_pin, ok=False)
            last_pin = pin
            peer = subprocess.Popen([helper, "mcp-bound", pin], cwd=home, env=env,
                                    stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL)
            try:
                def call(i, name, ok=True, **arguments):
                    req = dict(jsonrpc="2.0", id=i, method="tools/call",
                               params=dict(name=name, arguments=arguments))
                    peer.stdin.write(json.dumps(req).encode() + b"\n")
                    peer.stdin.flush()
                    assert select.select([peer.stdout], [], [], 10)[0]
                    response = json.loads(peer.stdout.readline())
                    assert response["id"] == i
                    result = response["result"]
                    assert result["isError"] == (not ok)
                    return json.loads(result["content"][0]["text"])

                items = call(1, "list_capabilities")["capabilities"]
                name = "gateway.asc" if is_asc else "gateway.models.openai"
                model, = [item for item in items if item["name"] == name]
                assert model["effect"] == ("phoneAppIdentity" if is_asc else "phoneGatewayRead")
                if is_asc:
                    call(21, "asc_request", False, reason="do not select", appId="999")
                else:
                    call(21, "asc_request", False, reason="not enrolled")
                assert model["policy"]["deadlineFromRequestSeconds"] == 60
                assert model["resource"] == registration["resource"]
                call(2, "provider_request_models", False, provider="anthropic", reason="different provider")
                task = call(3, "request_capability", capability=model["name"], why="preview check")
                assert task["resource"] == registration["resource"] and task["state"] == "pending"
                assert 0 < task["decisionDeadline"] - int(time.time()) <= 60
                call(4, "provider_read_models", False, id=task["requestId"])
                call(41, "asc_check", False, id=task["requestId"])
                call(5, "mac_finish")
            finally:
                peer.stdin.close()
                try:
                    peer.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    peer.kill()
                    peer.wait()
                peer.stdout.close()
        finally:
            daemon.terminate()
            try:
                daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.wait()
    path.chmod(0o622)
    run("catalog-binding", ok=False)
    path.chmod(0o600)
    retired = [hashlib.sha256(b"devkey.phone.key.v1\0" + p).hexdigest() for p in (reader, approver)]
    for denied in ([retired[0], "0" * 64], retired):
        for suffix in (".json", ".mirror.json"):
            write(root / ("revoked-keys" + suffix), denied)
        write(root / "revocation-floor.json", 2)
        run("catalog-binding", ok=False)


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0:
        raise SystemExit("Run as an ordinary user with Python assertions enabled.")
    with tempfile.TemporaryDirectory() as directory:
        check((Path(os.environ["CARGO_TARGET_DIR"]) / "debug/devkey").resolve(), Path(directory))
    print("Verified offline phone catalog enrollment for two providers and refused invalid or revoked bindings.")
    print("Verified bound MCP gateway discovery, pending read refusal and stale domain rejection.")
    print("Verified three SQLite enrollment lifecycles including ASC, rejected plans and stale activation refusal.")
