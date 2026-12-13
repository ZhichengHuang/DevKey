"""Install/remove the local instructions in a disposable, model-free Codex home."""
import base64
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
MARKET = ROOT / "integrations/codex"
PLUGIN = MARKET / "plugins/devkey"
ID = "devkey@devkey-local"
SKILL = Path("skills/devkey/SKILL.md")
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


def inspect(home, env, installed, bound):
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
        assert len(skills) == int(installed)
        if installed:
            skill, = skills
            assert skill["name"] == "devkey:devkey" and skill["enabled"] and skill["pluginId"] == ID
            assert Path(skill["path"]).read_bytes() == (PLUGIN / SKILL).read_bytes()
        servers = send("mcpServerStatus/list", dict(detail="toolsAndAuthOnly"), 3)["data"]
        assert [s["name"] for s in servers] == (["devkey"] if bound else [])
        if bound:
            thread = send("thread/start", dict(ephemeral=True, cwd=str(home), sandbox="read-only",
                                                approvalPolicy="never"), 4)["thread"]
            def call(name, number):
                result = send("mcpServer/tool/call", dict(threadId=thread["id"], server="devkey",
                                                         tool=name, arguments={}), number)
                assert not result.get("isError")
                return json.loads(result["content"][0]["text"])
            info = call("get_deployment", 5)
            assert info["bindingChecked"] and info["preview"] and info["name"] == "Plugin"
            assert call("mac_current_task", 6)["grant"] is None
    finally:
        timer.cancel()
        app.stdin.close()
        try:
            app.wait(timeout=5)
        except subprocess.TimeoutExpired:
            app.kill()
            app.wait()
        app.stdout.close()


def verify(home, helper):
    source = files(PLUGIN)
    assert set(source) == {Path(".codex-plugin/plugin.json"), SKILL}
    manifest = json.loads(source[Path(".codex-plugin/plugin.json")])
    assert set(manifest) == {"name", "version", "description", "license", "homepage", "skills", "interface"}
    assert manifest["skills"] == "./skills/"
    assert source[SKILL].endswith((ROOT / "devkey/codex/AGENTS.example.md").read_bytes())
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

    point = runpy.run_path(str(ROOT / ".github/kit/check-policy.py"))["public_point"]
    keys = ".".join(base64.b64encode(point()).decode() for _ in range(2))
    run(helper, "init", "Plugin", keys)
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
        inspect(home, env, True, True)
        remove(cache)
        assert json.loads(run(helper, "codex-doctor"))["status"] == "matched"
        inspect(home, env, False, True)
        cache = install()
        assert json.loads(run(helper, "codex-doctor"))["status"] == "matched"
        inspect(home, env, True, True)
        remove(cache)
        assert json.loads(run(helper, "codex-doctor"))["status"] == "matched"
        inspect(home, env, False, True)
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
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="dk-plugin-") as folder:
        verify(Path(folder).resolve(), Path(sys.argv[1]).resolve(strict=True))
    print("Verified Codex plugin before and after MCP binding, skill discovery, isolated preview and two removals.")
