"""Check cloud-client stdio and HTTP with throwaway identities, optionally using Codex app-server."""
import argparse
import contextlib
import http.client
import secrets
import socket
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
filters = parser.add_mutually_exclusive_group()
filters.add_argument("--http-only", action="store_true")
filters.add_argument("--gateway-only", action="store_true")
filters.add_argument("--probe-only", action="store_true")
options = parser.parse_args()
if not __debug__:
    parser.error("run without -O")
binary = options.binary.resolve()
route = dict(site="https://accounts.example.org",
             target=dict(gateway="catalog.example.org", provider="openai", environment="demo",
                         issuer="11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo"))
owner = base64.urlsafe_b64encode(b"a"*32).decode().rstrip("=")
server = "devkey_cloud"


def check_deployment(plan):
    resource = subprocess.run([binary, "cloud-route"], input=json.dumps(route), text=True,
                              capture_output=True, check=True, timeout=10).stdout.strip()
    assert len(resource) == 43
    expected = dict(scope="cloudTestCatalog", site=route["site"], resource=resource,
                    name="accounts.example.org", nameSource="siteHost",
                    approvalPage=None, approvalMethod="accountIPhone", app=None,
                    newEnvironments="deviceEnrollmentRequired", deployApprovals=False,
                    profiles=[], profileRequired=False, provider="openai", environment="demo",
                    localOnly=True, remoteChecked=False, identityMatched=True,
                    permissionChecked=False, enrollmentChecked=False, origin="test",
                    audience="https://catalog.example.org/openai/v1/models")
    assert {k: v for k, v in plan.items() if k != "probeGuard"} == expected
    assert owner not in json.dumps(plan) and route["target"]["issuer"] not in json.dumps(plan)


def timeout(*_):
    raise TimeoutError("No response from client")


signal.signal(signal.SIGALRM, timeout)


def start_remote(stack, work, env, args, private, allow, watch, codex):
    # Fresh bearer per listener. It must never appear in argv, TOML or tool output.
    key = secrets.token_hex(32)
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    prefix = [binary, *args[:args.index("mcp")], "mcp-http", str(port)]
    flags = args[args.index("mcp")+1:]
    probe = "--require-probe" in flags
    window = "--allow-window-status" in flags
    if not codex:
        for extra in [["--gateway"], ["--gateway", "--allow-health"], ["--allow-model-read"], ["--allow-window-status"]*2,
                      ["--allow-window-status", "--require-probe"], ["--allow-window-status", "--allow-request", "--exchange-wag"],
                      ["--allow-window-read"], ["--allow-window-status", "--allow-window-read"], ["--require-wag"],
                      ["--allow-request"], ["--exchange-wag"], ["--allow-watch"]*2, ["--require-probe"]*2]:
            bad = subprocess.run(prefix+extra, input=key+"\n", capture_output=True, text=True,
                                 cwd=work, env=env, timeout=3)
            assert bad.returncode and not bad.stdout and key not in bad.stderr
    child = subprocess.Popen(prefix+flags, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, text=True, cwd=work, env=env)

    def stop():
        child.terminate()
        out, err = child.communicate(timeout=5)
        assert not out and key not in err and "client.key" not in err

    stack.callback(stop)
    child.stdin.write(key+"\n")
    child.stdin.close()
    child.stdin = None
    url = f"http://127.0.0.1:{port}/mcp"
    signal.alarm(8)
    try:
        assert child.stderr.readline().strip() == f"DevKey MCP listening on {url}"
    finally:
        signal.alarm(0)
    if codex:
        env["DEVKEY_TEST_MCP_TOKEN"] = key
        return f'url = "{url}"\nbearer_token_env_var = "DEVKEY_TEST_MCP_TOKEN"'

    def send(method, params=None, *, sid=None, code=200, verb="POST", headers=(), notify=False, raw=None):
        msg = dict(jsonrpc="2.0", method=method, params=params or {})
        if not notify:
            msg["id"] = 1
        body = (raw or json.dumps(msg)) if verb == "POST" else None
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        try:
            conn.putrequest(verb, "/mcp", skip_host=True)
            defaults = {"Host": f"127.0.0.1:{port}", "Authorization": "Bearer "+key,
                        "Accept": "application/json, text/event-stream", "Content-Type": "application/json"}
            if sid:
                defaults["Mcp-Session-Id"] = sid
            if body:
                defaults["Content-Length"] = str(len(body))
            for name, value in headers:
                if value is None:
                    defaults.pop(name)
            for name, value in [*defaults.items(), *headers]:
                if value is not None:
                    conn.putheader(name, value)
            conn.endheaders(body.encode() if body else None)
            reply = conn.getresponse()
            assert reply.status == code, (reply.status, code)
            data = reply.read().decode()
            assert key not in data and reply.getheader("Cache-Control") == "no-store"
            if code >= 400:
                assert not data
            return reply.getheader("Mcp-Session-Id"), json.loads(data) if data else {}
        finally:
            conn.close()

    init = dict(clientInfo=dict(name="test", version="1"), capabilities={}, protocolVersion="2025-06-18")
    for extra, code in [
        ([("Authorization", None)], 401), ([("Origin", "https://browser.example.org")], 403),
        ([("Host", None), ("Host", "example.org")], 403),
        ([("Authorization", None), ("Authorization", "Bearer "+"1"*64)], 401),
        ([("Authorization", "Bearer other")], 400), ([("Cookie", "x=y")], 403),
        ([("Transfer-Encoding", "chunked")], 403), ([("Content-Length", "90")], 400),
        ([("X-Forwarded-Host", "example.org")], 403)]:
        send("initialize", init, headers=extra, code=code)
    send("", verb="GET", code=405)
    send("tools/list", code=400)
    send("initialize", raw='{"id":1, "id":2}', code=400)
    send("initialize", raw='[{}]', code=400)

    def connect():
        sid, data = send("initialize", init)
        assert len(sid) == 43 and sid not in json.dumps(data)
        assert data["result"]["protocolVersion"] == init["protocolVersion"]
        send("notifications/initialized", sid=sid, notify=True, code=202)
        return sid

    a, b = connect(), connect()
    assert a != b
    send("tools/list", sid="unknown", code=404)
    send("tools/list", sid=a, headers=[("MCP-Protocol-Version", "2025-11-25")], code=400)
    send("tools/list", sid=a, headers=[("Authorization", None)], code=401)
    expected = {"get_deployment", "list_capabilities", "get_status"}
    if window:
        expected.add("get_window_status")
    if probe:
        expected.add("check_enrollment")
    if allow:
        expected.add("request_grant")
    if watch:
        expected.add("wait_for_approval")
    assert {v["name"] for v in send("tools/list", sid=a)[1]["result"]["tools"]} == expected

    def tool(sid, name, args=None, fail=False):
        result = send("tools/call", dict(name=name, arguments=args or {}), sid=sid)[1]["result"]
        assert result["isError"] == fail
        return result.get("structuredContent", {})

    check_deployment(tool(a, "get_deployment"))
    tool(a, "get_deployment", {"owner": "other"}, fail=True)
    caps = tool(a, "list_capabilities")
    assert not any(caps[k] for k in ("collect", "macOperations", "gatewayRead", "returnsCredentials"))
    assert caps["oauthExchange"] == caps["catalogRequestEnabled"] == allow
    assert caps["windowStatusEnabled"] == window and not caps["windowRead"]
    tool(a, "get_window_status", {"device": "other"} if window else {}, fail=True)
    tool(a, "read_approved_models", fail=True)
    tool(a, "read_window_models", fail=True)
    assert caps["probeRequired"] == probe
    if probe:
        one = tool(a, "get_deployment")["probeGuard"]
        two = tool(b, "get_deployment")["probeGuard"]
        assert one != two and "requestGuard" not in tool(a, "get_status")
        # Cross-channel offers cannot be used even by the same operator.
        tool(b, "check_enrollment", dict(probeGuard=one), True)
        assert "probeGuard" not in tool(a, "get_deployment")
        assert not tool(b, "get_status")["probeFresh"]
        assert "requestGuard" not in tool(b, "get_status")
    elif allow:
        guard = tool(a, "get_status")["requestGuard"]
        assert guard != tool(b, "get_status")["requestGuard"]
        tool(b, "request_grant", dict(requestGuard=guard, environment="demo", provider="openai"), True)
        assert "requestGuard" not in tool(a, "get_status")
    send("", verb="DELETE", sid=a)
    send("tools/list", sid=a, code=404)
    assert tool(b, "get_status")["state"] == "empty" and not (private/"catalog-request.json").exists()
    print("Verified loopback HTTP MCP", allow, watch)


def write_config(config, section):
    (config/"config.toml").write_text(f'''model_provider = "devkey-test"
[model_providers.devkey-test]
name = "No model requests"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
supports_websockets = false

{section}
''')


def check_profile(work, env, config, private, keys, run, device, pin, args, codex):
    before = {p.name: p.read_bytes() for p in private.iterdir()}
    base, options = args[:args.index("mcp")], args[args.index("mcp")+1:]
    section = run(*base, "codex-config", *options, data={})
    assert section.startswith("[mcp_servers.devkey_cloud]\n")
    assert owner not in section and device not in section and "client.key" not in section
    assert pin in section and not (config/"config.toml").exists()
    entry = dict(name=server, enabled=True, disabled_reason=None,
                 transport=dict(type="stdio", command=str(binary), args=args, env=None,
                                env_vars=[], cwd=None),
                 enabled_tools=json.loads(next(line.split(" = ", 1)[1] for line in
                                               section.splitlines() if line.startswith("enabled_tools = "))),
                 disabled_tools=None, startup_timeout_sec=10.0, tool_timeout_sec=60.0)

    def verify(selected, fail=False):
        result = subprocess.run([binary, *base, "codex-check", *options],
                                input=selected if isinstance(selected, str) else json.dumps(selected), cwd=work, env=env,
                                text=True, capture_output=True, timeout=10)
        assert all(secret not in result.stdout + result.stderr for secret in
                   (pin, owner, device, "CANARY", str(private), str(keys)))
        if fail:
            assert result.returncode != 0 and not result.stdout
            return
        assert result.returncode == 0
        report = json.loads(result.stdout)
        assert report["identityMatched"] and report["profileMatched"] and report["localOnly"]
        assert not any(report[k] for k in ("permissionChecked", "enrollmentChecked", "runtimeChecked"))
        return report

    profile = verify(entry)
    if not codex and not options:
        # Even two valid clients on an identical route must not be interchangeable.
        for other_owner, other_device in [(owner, secrets.token_urlsafe(32)),
                                          (secrets.token_urlsafe(32), device)]:
            other_pin = run("cloud-pin", other_owner, other_device, data=route)
            verify(dict(entry, transport=dict(entry["transport"],
                   args=[*args[:2], other_pin, *args[3:]])), fail=True)
        verify(dict(entry, transport=dict(entry["transport"], env={"PRIVATE": "CANARY"})), fail=True)
        verify(dict(entry, transport=dict(entry["transport"], args=args+["--allow-request"])), fail=True)
        verify(dict(entry, enabled_tools=None), fail=True)
        for action in ("codex-config", "codex-check"):
            bad = subprocess.run([binary, *base[:2], "dc1-"+owner, *base[3:], action],
                                 input=json.dumps(entry), cwd=work, env=env, text=True,
                                 capture_output=True, timeout=10)
            assert bad.returncode != 0 and not bad.stdout and owner not in bad.stderr
    assert before == {p.name: p.read_bytes() for p in private.iterdir()}
    if codex:
        def selected(section):
            write_config(config, section)
            return subprocess.run(["codex", "mcp", "get", server, "--json"], env=env,
                                  cwd=work, check=True, text=True, capture_output=True, timeout=20).stdout

        if options == ["--require-probe"]:
            # Exercise an actual account switch with a second valid client on the same route.
            other = private.parent / "second client"
            other_owner = secrets.token_urlsafe(32)
            other_device = json.loads(run("init", other, data=dict(route, owner=other_owner)))["device"]
            other_pin = run("cloud-pin", other_owner, other_device, data=route)
            other_config = run("cloud-client", other, other_pin, "codex-config", *options, data={})
            verify(selected(other_config), fail=True)
        assert verify(selected(section)) == profile
    return profile


def exercise(work, allow, watch, read, window, codex, mounted, wag, remote, stack, spend, gateway, probe):
    endpoint = "devkey_gateway" if gateway else server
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
    if probe:
        args.append("--require-probe")
        if not codex:
            for extra in ["--require-probe", "--allow-window-status", "--gateway"]:
                bad = subprocess.run([binary, *args, extra], input="", cwd=work, env=env,
                                     capture_output=True, text=True, timeout=5)
                assert bad.returncode and not bad.stdout
    if gateway:
        if not codex:
            for extra in [["--allow-health"], ["--gateway", "--gateway"],
                          ["--gateway", "--allow-health", "--allow-health"],
                          ["--gateway", "--allow-watch"], ["--allow-request", "--gateway"],
                          ["--gateway", "--allow-health", "--allow-request"]]:
                bad = subprocess.run([binary, *args, *extra], input="", cwd=work, env=env,
                                     capture_output=True, text=True, timeout=5)
                assert bad.returncode and not bad.stdout
        args.append("--gateway")
        if gateway == "health":
            args.append("--allow-health")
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
    if spend:
        args.append("--allow-window-read")
    if not codex and (spend or not window or allow or watch):
        invalid = subprocess.run([binary, *args, "--allow-window-read"], env=env, cwd=work,
                                 input="", text=True, capture_output=True, timeout=5)
        assert invalid.returncode and not invalid.stdout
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
    transport = f"command = {json.dumps(str(binary))}\nargs = {json.dumps(args)}"
    if remote:
        transport = start_remote(stack, work, env, args, private, allow, watch, codex)
        if not codex:
            return
    profile = None
    section = f"[mcp_servers.{endpoint}]\n{transport}"
    if not gateway and not remote:
        profile = check_profile(work, env, config, private, keys, run, device, pin, args, codex)
    elif codex:
        write_config(config, section)
    if codex:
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
                    assert not remote or env["DEVKEY_TEST_MCP_TOKEN"] not in line
                    assert all(s not in line for s in (owner, device, pin, "client.key", "sk1."))
                    return reply["result"]
            raise RuntimeError(method)

        def tool(i, name, args=None, fail=False):
            if codex:
                result = rpc(i, "mcpServer/tool/call", dict(threadId=thread, server=endpoint,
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
                status = rpc(2, "mcpServerStatus/list", dict(serverName=endpoint, detail="toolsAndAuthOnly"))
                registered = next(s for s in status["data"] if s["name"] == endpoint)
                assert not registered.get("toolsError") and registered["tools"]
                tools = registered["tools"]
                thread = rpc(3, "thread/start", dict(ephemeral=True, cwd=str(work), sandbox="read-only",
                                                     approvalPolicy="never"))["thread"]["id"]
            else:
                init = rpc(1, "initialize", dict(clientInfo=info, capabilities={}, protocolVersion="2025-06-18"))
                assert init["serverInfo"]["name"] == "devkey-cloud"
                rpc(None, "notifications/initialized", {})
                tools = {item["name"]: item for item in rpc(2, "tools/list", {})["tools"]}
            if gateway:
                health = gateway == "health"
                assert set(tools) == ({"get_gateway", "check_gateway"} if health else {"get_gateway"})
                for name, spec in tools.items():
                    assert spec["annotations"]["readOnlyHint"] is True
                    assert spec["annotations"]["openWorldHint"] == (name == "check_gateway")
                    assert spec["inputSchema"]["additionalProperties"] is False
                before = {p.name: p.read_bytes() for p in private.iterdir()}
                plan = tool(4, "get_gateway")
                guard = plan.pop("checkGuard", None)
                assert plan == dict(schema=1, gateway="https://catalog.example.org", environment="demo",
                                    configuredRoute=dict(method="GET", provider="openai",
                                                         url="https://catalog.example.org/openai/v1/models"),
                                    origin="test", health=None, routes=[], token=None, credentialsReturned=False)
                if health:
                    assert isinstance(guard, str) and len(guard) == 43
                    # Reject a redirected check before transport. Never contact a public URL here.
                    if not codex:
                        tool(5, "check_gateway", dict(checkGuard=guard, url="https://canary.invalid"), fail=True)
                    else:
                        tool(5, "check_gateway", dict(checkGuard="A"*43 if guard != "A"*43 else "B"*43), fail=True)
                    assert tool(6, "get_gateway") == plan
                    tool(7, "check_gateway", dict(checkGuard=guard), fail=True)
                else:
                    assert guard is None
                if not codex:
                    for i, name in enumerate(["request_grant","get_status","wait_for_approval",
                                              "read_approved_models","read_window_models","check_gateway"], 10):
                        tool(i, name, fail=True)
                    tool(17, "get_gateway", dict(provider="gemini"), fail=True)
                assert before == {p.name: p.read_bytes() for p in private.iterdir()}
                print("Verified gateway-only MCP", "Codex" if codex else "stdio",
                      gateway, "separate" if mounted else "local")
                return
            if not codex:
                tool(24, "get_gateway", fail=True)
                tool(25, "check_gateway", fail=True)
            expected = {"get_status", "get_deployment", "list_capabilities"}
            if probe:
                expected.add("check_enrollment")
            if allow:
                expected.add("request_grant")
            if watch:
                expected.add("wait_for_approval")
            if read:
                expected.add("read_approved_models")
            if window:
                expected.add("get_window_status")
            if spend:
                expected.add("read_window_models")
            assert set(tools) == expected
            plan = tool(4, "get_deployment")
            check_deployment(plan)
            tool(91, "get_deployment", dict(environment="other"), fail=True)
            assert plan["environment"] == "demo" and not plan["enrollmentChecked"]
            assert ("probeGuard" in plan) == probe
            caps = tool(5, "list_capabilities")
            if profile is not None:
                assert set(profile["tools"]) == expected and profile["capabilities"] == caps
            assert caps["workloadAssertionRequired"] == bool(wag)
            assert caps["oauthExchange"] == (wag == "oauth")
            assert caps["separateKeyDirectory"] == mounted
            assert str(keys) not in json.dumps(caps)
            assert caps["windowStatusEnabled"] == window and caps["windowRead"] == spend
            assert caps["watchEnabled"] == watch
            assert caps["catalogRequestEnabled"] == allow and caps["phoneReviewRequired"]
            assert caps["collect"] == caps["gatewayRead"] == (read or spend)
            assert not any(caps[k] for k in ("returnsCredentials", "paidGeneration", "macOperations"))
            assert caps["catalogReviewLinkEnabled"] == allow
            assert caps["probeRequired"] == probe
            status_fields = tools["get_status"]["inputSchema"]["properties"]
            assert ("reviewId" in status_fields) == allow and "resumeId" in status_fields
            assert status_fields["summaryOnly"]["enum"] == [True]
            assert status_fields["outcomeId"]["pattern"] == status_fields["resumeId"]["pattern"]
            tool(74, "get_status", dict(outcomeId="cg-"+owner), fail=True)
            overview = tool(75, "get_status", dict(summaryOnly=True))
            assert overview == dict(localOnly=True, remoteChecked=False,
                deployment={k:v for k,v in plan.items() if k != "probeGuard"},
                capabilities=caps, catalog=dict(state="empty", expired=None, deadline=None),
                processBudget=dict(approvalChecksRemaining=8 if watch else 0,
                    windowChecksRemaining=4 if window else 0,
                    submissionAttemptsRemaining=int(allow), windowReadAttemptsRemaining=int(spend)))
            if not codex:
                tool(76, "get_status", dict(summaryOnly=True, resumeId="cg-"+owner), fail=True)
                tool(77, "get_status", dict(summaryOnly=False), fail=True)
            if watch:
                limits = tools["wait_for_approval"]["inputSchema"]["properties"]["maxChecks"]
                assert (limits["minimum"], limits["maximum"]) == (1, 4)
            status = tool(6, "get_status")
            assert tool(78, "get_status", dict(summaryOnly=True)) == overview
            tool(62, "get_status", dict(resumeId="cg-"+owner), fail=True)
            assert tool(63, "get_status") == status
            assert status["state"] == "empty" and status["localOnly"]
            if probe:
                guard = plan["probeGuard"]
                assert len(guard) == 43 and "requestGuard" not in status and not status["probeFresh"]
                # No real network I/O: invalidate the one chance with a foreign offer.
                tool(70, "check_enrollment", dict(probeGuard="a"*43 if guard != "a"*43 else "b"*43), fail=True)
                assert "probeGuard" not in tool(71, "get_deployment")
                assert tool(72, "get_status") == status
                if allow:
                    tool(73, "request_grant", dict(environment="demo", provider="openai",requestGuard=guard), fail=True)
                assert not (private/"catalog-request.json").exists()
                print("Verified cloud enrollment gate", "HTTP" if remote else "stdio",
                      "Codex" if codex else "raw", "submission" if allow else "check only")
                return
            assert ("requestGuard" in status) == allow and "review" not in status
            if allow or not codex:
                tool(60, "get_status", dict(reviewId="cg-"+owner), fail=True)
                assert tool(61, "get_status") == status
            if allow:
                bad_args = dict(environment="demo", provider="gemini", requestGuard=status["requestGuard"])
                if wag:
                    # The bound client must stop before issuing a request when
                    # the platform did not supply an assertion.
                    bad_args.update(provider="openai")
                tool(7, "request_grant", bad_args, fail=True)
                assert "requestGuard" not in tool(8, "get_status")
                spent = tool(79, "get_status", dict(summaryOnly=True))
                assert spent["processBudget"]["submissionAttemptsRemaining"] == 0
            elif not codex:
                tool(7, "request_grant", fail=True)
            if watch or not codex:
                tool(9, "wait_for_approval", dict(grantId="cg-"+owner, maxChecks=1), fail=True)
            if read or not codex:
                tool(10, "read_approved_models", dict(grantId="cg-"+owner, readGuard=owner), fail=True)
            if window or not codex:
                tool(11, "get_window_status", dict(provider="gemini"), fail=True)
            if spend or not codex:
                tool(12, "read_window_models", dict(environment="demo",provider="openai",windowGuard=owner), fail=True)
            if spend:
                tool(13, "read_window_models", fail=True)
            assert not (private/"catalog-request.json").exists()
            print("Verified", "Codex HTTP" if remote else "Codex" if codex else "stdio", "cloud MCP", "separate" if mounted else "local", wag or "device", sorted(tools))
        finally:
            signal.alarm(0)
            proc.stdin.close()
            try:
                proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def clean_fixture(work):
    # During app-server shutdown its plugin cache can gain new files or
    # lose a Git index.lock between directory enumeration and unlink.
    # Keep the private parent alive and never retry a tool call or a test.
    for attempt in range(6):
        try:
            shutil.rmtree(work)
            return
        except OSError as error:
            if error.errno not in (errno.ENOTEMPTY, errno.ENOENT) or attempt == 5:
                raise
            time.sleep(0.05 * (attempt + 1))


def configurations():
    if not options.gateway_only:
        for remote in ([True] if options.http_only else [False, True]):
            for allow in (False, True):
                wag = "oauth" if allow and remote else False
                yield allow, False, False, False, allow, wag, remote, False, None, True
    if options.probe_only:
        return
    if not options.http_only:
        for gateway in ("offline", "health"):
            for mounted in (False, True):
                yield False, False, False, False, mounted, False, False, False, gateway, False
    if options.gateway_only:
        return
    for config in catalog_configurations():
        yield (*config, None, False)


def catalog_configurations():
    if not options.http_only:
        for enabled, observe, read in [(False, False, False), (True, False, False), (False, True, False),
                                        (True, True, False), (True, True, True)]:
            modes = [(False, False), (True, False)]
            if enabled:
                modes.extend([(False, "direct"), (False, "oauth")])
            for window, wag in modes:
                for mounted in (False, True):
                    yield enabled, observe, read, window, mounted, wag, False, False
        for mounted in (False, True):
            yield False, False, False, True, mounted, False, False, True
    for watch in (False, True):
        yield False, watch, False, True, not watch, False, True, False
    for allow in (False, True):
        for watch in (False, True):
            yield allow, watch, False, False, watch, "oauth" if allow else None, True, False


for use_codex in ([False, True] if options.codex else [False]):
    for enabled, observe, read, window, mounted, wag, remote, spend, gateway, probe in configurations():
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp).resolve() / "fixture"
            work.mkdir(mode=0o700)
            try:
                with contextlib.ExitStack() as stack:
                    exercise(work, enabled, observe, read, window, use_codex, mounted, wag, remote, stack, spend, gateway, probe)
            finally:
                keys = work / "private volume"
                if keys.is_dir():
                    keys.chmod(0o700)
                clean_fixture(work)
