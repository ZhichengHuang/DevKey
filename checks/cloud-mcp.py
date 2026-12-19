"""Check cloud-client stdio with throwaway identities, optionally using Codex app-server."""
import argparse
import base64
import errno
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("binary", type=Path)
parser.add_argument("--codex", action="store_true")
options = parser.parse_args()
if not __debug__:
    parser.error("run without -O")
binary = options.binary.resolve()
route = dict(site="https://accounts.example.org",
             target=dict(gateway="catalog.example.org", provider="openai", environment="demo",
                         issuer="11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo"))
owner = base64.urlsafe_b64encode(b"a"*32).decode().rstrip("=")
server = "devkey_cloud"


def timeout(*_):
    raise TimeoutError("No response from client")


signal.signal(signal.SIGALRM, timeout)


def exercise(work, allow, watch, read, window, codex, mounted, wag):
    home = work / "isolated home"
    config = home / "codex"
    config.mkdir(mode=0o700, parents=True)
    env = dict(HOME=str(home), PATH=os.environ["PATH"], CODEX_HOME=str(config), NO_COLOR="1")
    private = home / "client"

    def run(*args, data):
        return subprocess.run([binary, *args], cwd=work, input=json.dumps(data), text=True, env=env,
                              capture_output=True, check=True, timeout=10).stdout.strip()

    device = json.loads(run("init", private, data=dict(route, owner=owner)))["device"]
    pin = run("cloud-pin", owner, device, data=route)
    args = ["cloud-client", str(private), pin]
    keys = work / "private volume"
    if mounted:
        keys.mkdir(mode=0o700)
        (private/"client.key").rename(keys/"client.key")
        (keys/"client.key").chmod(0o400)
        keys.chmod(0o500)
        args += ["--key-dir", str(keys)]
    args.append("mcp")
    if allow:
        args.append("--allow-request")
    if watch:
        args.append("--allow-watch")
    if read:
        args.append("--allow-model-read")
    if window:
        args.append("--allow-window-status")
        if not codex:
            duplicate = subprocess.run([binary, *args, "--allow-window-status"], env=env, cwd=work,
                                       input="", text=True, capture_output=True, timeout=5)
            assert duplicate.returncode and not duplicate.stdout
    if wag:
        args.append("--exchange-wag" if wag == "oauth" else "--require-wag")
    if not codex and (wag or not allow or window):
        for flag in ["--require-wag", "--exchange-wag"]:
            invalid = subprocess.run([binary, *args, flag], env=env, cwd=work,
                                     input="", text=True, capture_output=True, timeout=5)
            assert invalid.returncode and not invalid.stdout
    if not codex and (read or not (allow and watch)):
        invalid = subprocess.run([binary, *args, "--allow-model-read"], env=env, cwd=work,
                                 input="", text=True, capture_output=True, timeout=5)
        assert invalid.returncode and not invalid.stdout
    bad = subprocess.run([binary, *args[:2], "dc1-"+owner, *args[3:]], env=env, cwd=work,
                         input="", text=True, capture_output=True, timeout=5)
    assert bad.returncode and not bad.stdout
    command = [binary, *args]
    if codex:
        (config/"config.toml").write_text(f'''model_provider = "devkey-test"
[model_providers.devkey-test]
name = "No model requests"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
supports_websockets = false

[mcp_servers.{server}]
command = {json.dumps(str(binary))}
args = {json.dumps(args)}
''')
        command = ["codex", "app-server", "--stdio"]

    with subprocess.Popen(command, cwd=work, env=env, text=True, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as proc:
        def rpc(i, method, params):
            msg = dict(method=method, params=params)
            if not codex:
                msg["jsonrpc"] = "2.0"
            if i is not None:
                msg["id"] = i
            print(json.dumps(msg), file=proc.stdin, flush=True)
            if i is None:
                return
            for line in proc.stdout:
                reply = json.loads(line)
                if reply.get("id") == i and "method" not in reply:
                    assert "error" not in reply, method
                    assert all(s not in line for s in (owner, device, pin, "client.key", "sk1."))
                    return reply["result"]
            raise RuntimeError(method)

        def tool(i, name, args=None, fail=False):
            if codex:
                result = rpc(i, "mcpServer/tool/call", dict(threadId=thread, server=server,
                                                           tool=name, arguments=args or {}))
            else:
                result = rpc(i, "tools/call", dict(name=name, arguments=args or {}))
            assert result.get("isError", False) == fail, name
            if not fail:
                v = json.loads(result["content"][0]["text"])
                assert codex or result["structuredContent"] == v
                return v

        signal.alarm(60)
        try:
            info = dict(name="devkey_test", version="0.1.0")
            if codex:
                rpc(1, "initialize", dict(clientInfo=info, capabilities={"experimentalApi": True}))
                rpc(None, "initialized", {})
                status = rpc(2, "mcpServerStatus/list", dict(serverName=server, detail="toolsAndAuthOnly"))
                registered = next(s for s in status["data"] if s["name"] == server)
                assert not registered.get("toolsError")
                tools = registered["tools"]
                thread = rpc(3, "thread/start", dict(ephemeral=True, cwd=str(work), sandbox="read-only",
                                                     approvalPolicy="never"))["thread"]["id"]
            else:
                init = rpc(1, "initialize", dict(clientInfo=info, capabilities={}, protocolVersion="2025-06-18"))
                assert init["serverInfo"]["name"] == "devkey-cloud"
                rpc(None, "notifications/initialized", {})
                tools = {item["name"]: item for item in rpc(2, "tools/list", {})["tools"]}
            expected = {"get_status", "get_deployment", "list_capabilities"}
            if allow:
                expected.add("request_grant")
            if watch:
                expected.add("wait_for_approval")
            if read:
                expected.add("read_approved_models")
            if window:
                expected.add("get_window_status")
            assert set(tools) == expected
            assert tool(4, "get_deployment")["environment"] == "demo"
            caps = tool(5, "list_capabilities")
            assert caps["workloadAssertionRequired"] == bool(wag)
            assert caps["oauthExchange"] == (wag == "oauth")
            assert caps["separateKeyDirectory"] == mounted
            assert str(keys) not in json.dumps(caps)
            assert caps["windowStatusEnabled"] == window and caps["windowRead"] is False
            assert caps["watchEnabled"] == watch
            assert caps["catalogRequestEnabled"] == allow and caps["phoneReviewRequired"]
            assert caps["collect"] == caps["gatewayRead"] == read
            assert not any(caps[k] for k in ("returnsCredentials", "paidGeneration", "macOperations"))
            status = tool(6, "get_status")
            assert status["state"] == "empty" and status["localOnly"]
            assert ("requestGuard" in status) == allow
            if allow:
                bad_args = dict(environment="demo", provider="gemini", requestGuard=status["requestGuard"])
                if wag:
                    # The bound client must stop before issuing a request when
                    # the platform did not supply an assertion.
                    bad_args.update(provider="openai")
                tool(7, "request_grant", bad_args, fail=True)
                assert "requestGuard" not in tool(8, "get_status")
            elif not codex:
                tool(7, "request_grant", fail=True)
            if watch or not codex:
                tool(9, "wait_for_approval", dict(grantId="cg-"+owner), fail=True)
            if read or not codex:
                tool(10, "read_approved_models", dict(grantId="cg-"+owner, readGuard=owner), fail=True)
            if window or not codex:
                tool(11, "get_window_status", dict(provider="gemini"), fail=True)
            assert not (private/"catalog-request.json").exists()
            print("Verified", "Codex" if codex else "stdio", "cloud MCP", "separate" if mounted else "local", wag or "device", sorted(tools))
        finally:
            signal.alarm(0)
            proc.stdin.close()
            try:
                proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def clean_fixture(work):
    # The app-server may finish writing its plugin cache during shutdown.
    # Keep the private parent alive and never retry a tool call or a test.
    for attempt in range(6):
        try:
            shutil.rmtree(work)
            return
        except OSError as error:
            if error.errno != errno.ENOTEMPTY or attempt == 5:
                raise
            time.sleep(0.05 * (attempt + 1))


for use_codex in ([False, True] if options.codex else [False]):
    for enabled, observe, read in [(False, False, False), (True, False, False), (False, True, False),
                                   (True, True, False), (True, True, True)]:
        for window, wag in [(False, False), (True, False)] + ([(False, "direct"), (False, "oauth")] if enabled else []):
            for mounted in [False, True]:
                with tempfile.TemporaryDirectory() as tmp:
                    work = Path(tmp).resolve() / "fixture"
                    work.mkdir(mode=0o700)
                    try:
                        exercise(work, enabled, observe, read, window, use_codex, mounted, wag)
                    finally:
                        keys = work / "private volume"
                        if keys.is_dir():
                            keys.chmod(0o700)
                        clean_fixture(work)
