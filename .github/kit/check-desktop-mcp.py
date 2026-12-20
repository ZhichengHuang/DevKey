"""Verify the standalone desktop observer, without controlling a desktop or calling a model."""
import json
import os
from pathlib import Path
import runpy
import signal
import subprocess
import sys

tool = Path(sys.argv[1]).resolve(strict=True)
codex = "--codex" in sys.argv[2:]
signing = "--signing" in sys.argv[2:]
mac = sys.platform == "darwin"
assert __debug__ and (not mac or os.environ.get("GITHUB_ACTIONS") == "true")
server = "devkey_desktop"
signal.alarm(60)
fixture = runpy.run_path(str(Path(__file__).with_name("codex-fixture.py")))["fixture"]
with fixture() as root:
    home = root / "private"
    home.mkdir(mode=0o700)
    env = dict(HOME=os.environ["HOME"] if mac else str(root),
               PATH=os.environ["PATH"], CODEX_HOME=str(home), NO_COLOR="1")
    args = ["mcp"]
    if signing:
        args.append("--signing-keychain")
        env["DEVKEY_SIGNING_KEYCHAIN"] = os.environ.get("DEVKEY_FIXTURE_CHAIN", str(root / "PRIVATE_CANARY"))
    command = [tool, *args]
    if codex:
        (home / "config.toml").write_text(f'''model_provider = "devkey-test"
[model_providers.devkey-test]
name = "No model requests"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
supports_websockets = false

[mcp_servers.devkey_desktop]
command = {json.dumps(str(tool))}
args = {json.dumps(args)}
env_vars = ["DEVKEY_SIGNING_KEYCHAIN"]
tool_timeout_sec = 315
''')
        command = ["codex", "app-server", "--stdio"]
    with subprocess.Popen(command, cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          text=True) as proc:
        def rpc(number, method, params):
            msg = dict(method=method, params=params)
            if not codex:
                msg["jsonrpc"] = "2.0"
            if number is not None:
                msg["id"] = number
            print(json.dumps(msg), file=proc.stdin, flush=True)
            if number is None:
                return
            for line in proc.stdout:
                reply = json.loads(line)
                if reply.get("id") == number and "method" not in reply:
                    assert "error" not in reply and "PRIVATE_CANARY" not in line, method
                    return reply["result"]
            raise RuntimeError(method)

        def call(number, name, args):
            if codex:
                return rpc(number, "mcpServer/tool/call", dict(threadId=thread, server=server,
                                                             tool=name, arguments=args))
            return rpc(number, "tools/call", dict(name=name, arguments=args))

        try:
            info = dict(name="devkey_test", version="0.1.0")
            if codex:
                rpc(1, "initialize", dict(clientInfo=info, capabilities={"experimentalApi": True}))
                rpc(None, "initialized", {})
                status = rpc(2, "mcpServerStatus/list", dict(serverName=server, detail="toolsAndAuthOnly"))
                tools = next(s for s in status["data"] if s["name"] == server)["tools"]
                thread = rpc(3, "thread/start", dict(ephemeral=True, cwd=str(root), sandbox="read-only",
                                                      approvalPolicy="never"))["thread"]["id"]
            else:
                init = rpc(1, "initialize", dict(clientInfo=info, capabilities={}, protocolVersion="2025-06-18"))
                assert init["serverInfo"]["name"] == "devkey-desktop"
                rpc(None, "notifications/initialized", {})
                tools = {item["name"]: item for item in rpc(2, "tools/list", {})["tools"]}
            signing_tool = "get_signing_keychain_status"
            assert set(tools) == {"get_desktop_status", "wait_for_lock_clear"} | ({signing_tool} if signing else set())
            if signing:
                assert call(7, signing_tool, {"path": "PRIVATE_CANARY"})["isError"]
                check = call(8, signing_tool, {})
                if mac:
                    assert not check.get("isError")
                    expected = os.environ.get("DEVKEY_FIXTURE_STATUS", "invalid")
                    report = json.loads(check["content"][0]["text"])
                    assert report == {"signingKeychain": expected, "signingTested": False}, expected
                    print("Verified signing metadata via Codex" if codex else "Verified signing metadata via stdio", expected)
                else:
                    assert check["isError"]
            elif not codex:
                assert call(7, signing_tool, {})["isError"]
            for item in tools.values():
                assert item["inputSchema"]["additionalProperties"] is False
                assert item["annotations"]["readOnlyHint"] is True
            assert call(4, "wait_for_lock_clear", {"seconds": 10})["isError"]
            assert call(5, "get_desktop_status", {"path": "PRIVATE_CANARY"})["isError"]
            result = call(6, "get_desktop_status", {})
            if mac:
                assert not result.get("isError")
                v = json.loads(result["content"][0]["text"])
                if not codex or result.get("structuredContent") is not None:
                    assert v == result["structuredContent"]
                assert set(v) == {"screen", "defaultFileKeychain", "uiTested", "signingTested"}
                assert v["screen"] in ("unknown", "locked", "noLockSignal")
                assert v["defaultFileKeychain"] in ("unknown", "locked", "unlocked")
                assert v["uiTested"] is False and v["signingTested"] is False
            else:
                assert result["isError"] and "Apple Silicon Mac" in result["content"][0]["text"]
        finally:
            proc.stdin.close()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
signal.alarm(0)
print("Verified", "three" if signing else "two", "read-only desktop tools and platform checks via", "Codex" if codex else "stdio")
