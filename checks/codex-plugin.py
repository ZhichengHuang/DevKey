"""Install/remove the local instructions in a disposable, model-free Codex home."""
import base64
import http.server
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
MARKET = ROOT / "integrations/codex"
PLUGIN = MARKET / "plugins/devkey"
ID = "devkey@devkey-local"
SKILLS = {f"devkey:{name}": Path(f"skills/{name}/SKILL.md") for name in ("devkey", "keys", "need", "pair", "app", "gateway", "approve-link", "cloud-setup")}
POLICIES = [Path(f"skills/{name}/agents/openai.yaml") for name in ("need", "pair", "app", "gateway", "approve-link", "cloud-setup")]
OFFLINE = '''model_provider = "devkey-test"
[model_providers.devkey-test]
name = "No model requests"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
supports_websockets = false
'''


def files(root):
    paths = list(root.rglob("*"))
    assert not any(p.is_symlink() for p in paths)
    return {p.relative_to(root): p.read_bytes() for p in paths if p.is_file()}


def inspect(home, env, installed, bound, *, multiple=False):
    app = subprocess.Popen(["codex", "app-server", "--stdio"], cwd=home, env=env,
                           stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    timer = threading.Timer(40, app.kill)
    timer.start()

    def send(method, params, number=None):
        packet = dict(method=method, params=params)
        if number is not None:
            packet["id"] = number
        app.stdin.write(json.dumps(packet).encode() + b"\n")
        app.stdin.flush()
        if number is None:
            return
        for line in app.stdout:
            response = json.loads(line)
            if response.get("id") == number and "method" not in response:
                return response["result"]
        raise RuntimeError(method)

    try:
        send("initialize", dict(clientInfo=dict(name="devkey_test", version="0.1.0"),
                                capabilities=dict(experimentalApi=True)), 1)
        send("initialized", {})
        data = send("skills/list", dict(cwds=[str(home)], forceReload=True), 2)["data"]
        row, = data
        assert not row["errors"]
        skills = [s for s in row["skills"] if "devkey" in s["name"]]
        assert sorted(s["name"] for s in skills) == (sorted(SKILLS) if installed else [])
        for skill in skills:
            assert skill["enabled"] and skill["pluginId"] == ID
            assert Path(skill["path"]).read_bytes() == (PLUGIN / SKILLS[skill["name"]]).read_bytes()
        servers = send("mcpServerStatus/list", dict(detail="toolsAndAuthOnly"), 3)["data"]
        assert sorted(s["name"] for s in servers) == (["devkey", "devkey_grants"] if bound else [])
        if bound:
            thread = send("thread/start", dict(ephemeral=True, cwd=str(home), sandbox="read-only",
                                                approvalPolicy="never"), 4)["thread"]
            def call(name, number, server="devkey", **args):
                result = send("mcpServer/tool/call", dict(threadId=thread["id"], server=server,
                                                         tool=name, arguments=args), number)
                assert not result.get("isError")
                return json.loads(result["content"][0]["text"])
            gateway = call("get_deployment", 21, server="devkey_grants")
            assert gateway == dict(name="Plugin", scope="localTestGrant", pool="test", env="demo",
                                  profile=None if multiple else "openai",
                                  profiles=["openai", "anthropic"] if multiple else ["openai"],
                                  profileRequired=multiple, audience="https://gateway.example.com",
                                  approvalMethod="pairedIPhone", paused=False, stopped=False,
                                  app=True, approvalPage=None, newEnvironments="localPairingRequired",
                                  deployApprovals=False, recoveryRequired=False, remoteChecked=False,
                                  phoneRevoked=False, renewsWithoutOwner=False, returnsCredentials=False)
            grants, = (s for s in servers if s["name"] == "devkey_grants")
            schema = grants["tools"]["request_grant"]["inputSchema"]
            assert schema["properties"]["profile"]["enum"] == gateway["profiles"]
            assert schema["required"] == (["why", "profile"] if multiple else ["why"]) + ["requestGuard"]
            assert schema["properties"]["requestGuard"]["maxLength"] == 36
            local, = (s for s in servers if s["name"] == "devkey")
            capability = local["tools"]["request_capability"]["inputSchema"]
            for field in ("title", "spend"):
                assert schema["properties"][field] == capability["properties"][field]
                assert field not in grants["tools"]["add_reason"]["inputSchema"]["properties"]
            idle = call("get_status", 22, server="devkey_grants")
            assert idle["grant"] is None and len(idle["requestGuard"]) == 36
            assert idle == call("get_status", 23, server="devkey_grants")
            assert "reviewId" in grants["tools"]["get_status"]["inputSchema"]["properties"]
            info = call("get_deployment", 5)
            assert info["scope"] == "macConnection"
            assert all(info[k] is False for k in ("stopped", "phoneRevoked", "recoveryRequired"))
            assert info["bindingChecked"] and info["preview"] and info["name"] == "Plugin"
            assert call("mac_current_task", 6)["grant"] is None
            assert call("get_status", 7)["task"] is None
            if installed:
                verify_request(call, home)
    finally:
        timer.cancel()
        app.stdin.close()
        try:
            app.wait(timeout=5)
        except subprocess.TimeoutExpired:
            app.kill()
            app.wait()
        app.stdout.close()


def verify_selection(home, env, config, installed):
    """Capture the CLI's initial input at loopback. Never return model output."""
    requests = []

    class Capture(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            self.connection.settimeout(5)
            size = int(self.headers["Content-Length"])
            assert self.path == "/v1/responses" and 0 < size < 2**20
            assert self.headers.get("Content-Encoding", "identity") == "identity"
            requests.append(json.loads(self.rfile.read(size))["input"])
            self.send_response(400)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(b'{"error":{"message":"fixture end","type":"invalid_request_error"}}')

        def log_message(self, *args):
            pass

    assert "http://127.0.0.1:1/v1" in config.read_text()
    with http.server.HTTPServer(("127.0.0.1", 0), Capture) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            local = f'model_providers.devkey-test.base_url="http://127.0.0.1:{server.server_port}/v1"'
            for name in (None, *SKILLS):
                prompt = ("$" + name + " " if name else "") + "Check the current status only."
                requests.clear()
                result = subprocess.run(
                    ["codex", "exec", "--skip-git-repo-check", "--ephemeral", "--sandbox",
                     "read-only", "-m", "gpt-5.4", "-c", local, prompt],
                    cwd=home, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=25,
                )
                assert result.returncode != 0
                entries, = requests
                blocks = [part["text"] for item in entries if item.get("type") == "message"
                          for part in item["content"] if part.get("type") == "input_text"]
                assert prompt in blocks
                menu = "\n".join(b for b in blocks if b.startswith("<skills_instructions>"))
                assert "devkey:need" not in menu and "devkey:pair" not in menu and "devkey:app" not in menu
                assert "devkey:cloud-setup" not in menu
                assert "devkey:gateway" not in menu and "devkey:approve-link" not in menu
                assert ("devkey:keys" in menu) == installed
                chosen = [b for b in blocks if b.startswith("<skill>")]
                if installed and name:
                    skill, = chosen
                    assert f"<name>{name}</name>" in skill
                    assert (PLUGIN / SKILLS[name]).read_text().strip() in skill
                else:
                    assert not chosen
        finally:
            server.shutdown()
            thread.join()


def verify_request(call, home):
    # Exercise the request-only path with a registered preview target. No model
    # decides what to call, no phone is paired, and the test never performs it.
    audit = home / ".devkey/audit.jsonl"
    before = audit.read_bytes()
    listing = call("list_capabilities", 8)
    operations = call("mac_list_operations", 9)
    assert listing["env"] == operations["project"] == "Plugin"
    assert listing["preview"] and operations["preview"]
    cap, = (c for c in listing["capabilities"] if c["name"] == "network.https")
    assert cap["policy"] == operations["approvalPolicy"]["operations"]["network.https"]
    assert cap["effect"] == "simulation"
    target = dict(operation=cap["operation"], resource=cap["resource"])
    assert target["operation"] == "network.https"
    assert call("mac_check_network", 10, **target)["readiness"] == "ready"
    assert audit.read_bytes() == before
    guard = call("get_status", 19)["requestGuard"]
    assert len(guard) == 36
    details = dict(title="Preview connection test", spend=dict(limitUsd=3.25, estimateUsd=0.05, services=["demo"]))
    pending = call("request_capability", 11, capability=cap["name"], why="Check preview HTTPS only",
                   requestGuard=guard, **details)
    assert all(pending[key] == value for key, value in details.items())
    assert guard not in json.dumps(pending)
    assert pending["state"] == "pending" and pending["approvalLink"] is None
    assert pending["env"] == "Plugin" and pending["resource"] == target["resource"]
    assert pending["capability"] == cap["name"] and pending["operation"] == target["operation"]
    assert call("wait_for_approval", 12, ticket=pending["ticket"], seconds=0) == pending
    for number in (13, 15):
        status = call("get_status", number)
        current = call("mac_current_task", number + 1)
        grant = current["grant"]
        assert grant["state"] == status["task"]["state"] == "waiting"
        assert grant["scope"]["id"] == status["task"]["id"] == pending["requestId"]
        assert grant["checkCode"] == pending["checkCode"]
        assert grant["scope"]["details"] == details
        assert not current["receipts"] and not current["networkConfirmed"]
        assert not status["liveGrants"] and len(status["waiting"]) == 1
        assert pending["ticket"] not in json.dumps([status, current])
        assert "review" not in status
    hint = call("get_status", 22, reviewId=pending["requestId"])["review"]
    assert re.fullmatch(r"devkey-pair://review/v1/[a-f0-9]{64}", hint["url"])
    assert hint == dict(url=hint["url"], id=pending["requestId"], checkCode=pending["checkCode"],
                        deadline=grant["scope"]["deadline"])
    after = audit.read_bytes()
    assert hint["url"].encode() not in after
    assert details["title"].encode() not in after and b"limitUsd" not in after
    assert after.startswith(before) and pending["ticket"].encode() not in after
    entry, = after[len(before):].splitlines()
    assert json.loads(entry)["event"] == "requested" and json.loads(entry)["id"] == pending["requestId"]
    # Explicit fixture cleanup outside the skill, on the same connection.
    end = call("mac_finish", 17, id=pending["requestId"])
    assert end["finished"] and end["id"] == pending["requestId"] and end["auditRecorded"]
    assert end["stateBeforeFinish"] == "waiting" and not end["restoredOnFinish"]
    final = audit.read_bytes()
    assert final.startswith(after)
    entry, = final[len(after):].splitlines()
    assert json.loads(entry)["event"] == "finished" and json.loads(entry)["id"] == pending["requestId"]
    receipt = call("get_status", 20, finishId=pending["requestId"])
    assert receipt["finishReceipt"] == end and "requestGuard" not in receipt
    idle = call("get_status", 18)
    assert idle["task"] is None and idle["requestGuard"] != guard
    assert audit.read_bytes() == final and guard.encode() not in final
    assert not (home / ".devkey/pending-network.json").exists()


def verify(home, helper):
    source = files(PLUGIN)
    assert set(source) == {Path(".codex-plugin/plugin.json"), *POLICIES, *SKILLS.values()}
    manifest = json.loads(source[Path(".codex-plugin/plugin.json")])
    assert set(manifest) == {"name", "version", "description", "license", "homepage", "skills", "interface"}
    assert manifest["skills"] == "./skills/"
    for policy in POLICIES:
        assert source[policy] == b"policy:\n  allow_implicit_invocation: false\n"
    assert source[SKILLS["devkey:devkey"]].endswith((ROOT / "devkey/codex/AGENTS.example.md").read_bytes()), (
        "Sync the devkey skill with devkey/codex/AGENTS.example.md and update the plugin version."
    )
    codex = home / "codex"
    codex.mkdir(mode=0o700)
    env = dict(HOME=str(home), CODEX_HOME=str(codex), PATH=os.environ["PATH"])
    config = codex / "config.toml"
    config.write_text(OFFLINE)
    config.chmod(0o600)

    def run(*args):
        return subprocess.run(args, cwd=home, env=env, stdin=subprocess.DEVNULL,
                              capture_output=True, check=True, timeout=30).stdout

    def plugin(*args):
        return json.loads(run("codex", "plugin", *args, "--json"))

    def install():
        added = plugin("marketplace", "add", str(MARKET))
        assert added["marketplaceName"] == "devkey-local" and not added["alreadyAdded"]
        result = plugin("add", ID)
        assert result["pluginId"] == ID and result["version"] == manifest["version"]
        cache = Path(result["installedPath"])
        assert cache.is_relative_to(codex) and files(cache) == source
        entry, = plugin("list", "--marketplace", "devkey-local")["installed"]
        assert entry["pluginId"] == ID and entry["enabled"]
        return cache

    def remove(cache):
        assert plugin("remove", ID)["pluginId"] == ID
        assert not cache.exists()
        assert plugin("marketplace", "remove", "devkey-local")["marketplaceName"] == "devkey-local"

    cache = install()
    inspect(home, env, True, False)
    verify_selection(home, env, config, True)
    remove(cache)
    verify_selection(home, env, config, False)
    cache = install()

    point = runpy.run_path(str(ROOT / ".github/kit/check-policy.py"))["public_point"]
    keys = ".".join(base64.b64encode(point()).decode() for _ in range(2))
    run(helper, "init", "Plugin", keys)
    gateway = home / ".devkey/gateway.json"
    gateway.write_text(json.dumps(dict(environment="demo", host="gateway.example.com", providers=["openai", "anthropic"])))
    gateway.chmod(0o600)
    network = home / ".devkey/network.json"
    network.write_bytes((ROOT / "devkey/macos/network.example.json").read_bytes())
    network.chmod(0o600)
    daemon = subprocess.Popen([helper, "serve"], cwd=home, env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 10
        while not (home / ".devkey/control.sock").exists():
            assert daemon.poll() is None and time.monotonic() < deadline
            time.sleep(0.05)
        binding = run(helper, "codex-config")
        assert b'"mcp-bound"' in binding
        with config.open("ab") as f:
            f.write(b"\n" + binding)
            f.write((f'\n[mcp_servers.devkey_grants]\ncommand = {json.dumps(str(helper))}\n'
                     'args = ["grant-mcp", "demo", "openai", "gateway.example.com"]\n').encode())
        inspect(home, env, True, True)
        remove(cache)
        assert json.loads(run(helper, "codex-doctor"))["status"] == "matched"
        inspect(home, env, False, True)
        fixed = config.read_text()
        original = '["grant-mcp", "demo", "openai", "gateway.example.com"]'
        assert fixed.count(original) == 1
        config.write_text(fixed.replace(original,
            '["grant-mcp", "demo", "--profiles", "openai,anthropic", "gateway.example.com"]'))
        multiple = config.read_bytes()
        cache = install()
        assert json.loads(run(helper, "codex-doctor"))["status"] == "matched"
        inspect(home, env, True, True, multiple=True)
        remove(cache)
        assert json.loads(run(helper, "codex-doctor"))["status"] == "matched"
        inspect(home, env, False, True, multiple=True)
        assert config.read_bytes() == multiple
        print("Verified single and multiple grant profiles across Codex plugin installation and removal.")
    finally:
        daemon.terminate()
        try:
            daemon.wait(timeout=5)
        except subprocess.TimeoutExpired:
            daemon.kill()
            daemon.wait()


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or len(sys.argv) != 2:
        sys.exit("Run as a regular user: python3 -I checks/codex-plugin.py HELPER")
    fixture = runpy.run_path(str(ROOT / ".github/kit/codex-fixture.py"))["fixture"]
    with fixture(dir="/tmp", prefix="dk-plugin-") as home:
        verify(home, Path(sys.argv[1]).resolve(strict=True))
    print("Verified eight Codex skills, explicit cloud-setup, approve-link, gateway, app, need and pair selection, HTTPS request without execution and removal.")
