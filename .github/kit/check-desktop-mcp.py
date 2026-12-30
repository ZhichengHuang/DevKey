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
identity_wait = "--identity-wait" in sys.argv[2:]
build_review = "--build-review" in sys.argv[2:]
default_build = "--default-build" in sys.argv[2:]
review = "--signing-review" in sys.argv[2:]
file_watch = "--signing-watch" in sys.argv[2:]
default_watch = "--default-watch" in sys.argv[2:]
default_review = "--default-review" in sys.argv[2:]
default_cycle = "--default-cycle" in sys.argv[2:]
signing_cycle = "--signing-cycle" in sys.argv[2:]
cycle = default_cycle or signing_cycle
policy = "--signing-policy" in sys.argv[2:]
signing = "--signing" in sys.argv[2:]
watch = "--screen-watch" in sys.argv[2:]
screen = "--screen-only" in sys.argv[2:] or watch
flag = "--screen-watch" if watch else "--screen-only"
build = "mac" if "--build-mac" in sys.argv[2:] else "ios" if "--build-ios" in sys.argv[2:] else None
assert sum([screen, signing, policy, file_watch, review, default_watch, default_review, default_cycle, signing_cycle, bool(build)]) <= 1
event_tool = "wait_for_screen_interruption"
reader = "get_screen_status" if screen else "get_desktop_status"
mac = sys.platform == "darwin"
assert __debug__ and (not mac or os.environ.get("GITHUB_ACTIONS") == "true")
server = "devkey_screen_a" if screen else "devkey_desktop"
if default_build:
    assert build and codex
if build:
    assert not (build_review and identity_wait)
    server = "devkey_build_review" if build_review else "devkey_build"
    if default_build:
        server = "devkey_default_build"
    if identity_wait:
        server = "devkey_default_identity" if default_build else "devkey_identity"
signal.alarm(60)
fixture = runpy.run_path(str(Path(__file__).with_name("codex-fixture.py")))["fixture"]
def check_screen(data, first=True):
    expected = {"screen": data["screen"], "uiTested": False, "resumeAllowed": False}
    assert data["screen"] in ("unknown", "locked", "noLockSignal")
    if watch:
        if first:
            assert data["interval"] == ("interrupted" if data["screen"] == "unknown" else "firstCheck")
            assert not data["lockObserved"]
        else:
            assert data["interval"] in ("sampled", "interrupted")
            assert isinstance(data["lockObserved"], bool)
        expected.update(interval=data["interval"], lockObserved=data["lockObserved"])
    assert data == expected

with fixture() as root:
    home = root / "private"
    home.mkdir(mode=0o700)
    env = dict(HOME=os.environ["HOME"] if mac else str(root),
               PATH=os.environ["PATH"], CODEX_HOME=str(home), NO_COLOR="1")
    args = ["mcp"]
    allowed = ["DEVKEY_SIGNING_KEYCHAIN"]
    if build:
        if identity_wait:
            args = ["mcp-wait"]
        if build_review:
            args = ["mcp-wait-review"]
        args.append(build)
        env["DEVKEY_SIGNING_KEYCHAIN"] = os.environ.get("DEVKEY_FIXTURE_CHAIN", str(root / "PRIVATE_CANARY"))
        var = f"DEVKEY_{build.upper()}_IDENTITY"
        env[var] = "Apple Development: PRIVATE_CANARY"
        allowed.append(var)
        if default_build:
            # Exercise explicit selection/discovery but never request the
            # runner's identity list. Only synthetic fixtures use valid labels.
            args.append("--default-file")
            del env["DEVKEY_SIGNING_KEYCHAIN"]
            env[var] = "PRIVATE_CANARY_INVALID_LABEL"
            allowed = [var]
    if cycle:
        args.append("--default-cycle" if default_cycle else "--signing-cycle")
        env["DEVKEY_SIGNING_KEYCHAIN"] = str(root / "PRIVATE_CANARY")
    if default_watch or default_review:
        args.append("--default-watch" if default_watch else "--default-review")
        env["DEVKEY_SIGNING_KEYCHAIN"] = str(root / "PRIVATE_CANARY")
    if signing or policy or file_watch or review:
        if review:
            args.append("--signing-review")
        else:
            args.append("--signing-watch" if file_watch else "--signing-policy" if policy else "--signing-keychain")
        env["DEVKEY_SIGNING_KEYCHAIN"] = os.environ.get("DEVKEY_FIXTURE_CHAIN", str(root / "PRIVATE_CANARY"))
    if screen:
        args.append(flag)
        env["DEVKEY_SIGNING_KEYCHAIN"] = str(root / "PRIVATE_CANARY")
    command = [tool, *args]
    if codex:
        (home / "config.toml").write_text(f'''model_provider = "devkey-test"
[model_providers.devkey-test]
name = "No model requests"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
supports_websockets = false

[mcp_servers.{server}]
command = {json.dumps(str(tool))}
args = {json.dumps(args)}
env_vars = {json.dumps(allowed)}
tool_timeout_sec = 315
''')
        if screen:
            # Two local processes under separate names, never a real SSH
            # connection or evidence of a second physical desktop.
            with (home / "config.toml").open("a") as config:
                config.write(f"""
[mcp_servers.devkey_screen_b]
command = {json.dumps(str(tool))}
args = ["mcp", "{flag}"]
tool_timeout_sec = 315
""")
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
                if file_watch and not codex:
                    assert reply.get("id") != 55, "unexpected response to cancelled watch"
                if reply.get("id") == number and "method" not in reply:
                    assert "error" not in reply and "PRIVATE_CANARY" not in line, method
                    return reply["result"]
            raise RuntimeError(method)

        def call(number, name, args, endpoint=server):
            if codex:
                return rpc(number, "mcpServer/tool/call", dict(threadId=thread, server=endpoint,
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
                assert init["serverInfo"]["name"] == ("devkey-signing-check" if build else "devkey-desktop")
                rpc(None, "notifications/initialized", {})
                tools = {item["name"]: item for item in rpc(2, "tools/list", {})["tools"]}
            signing_tool = "get_signing_keychain_status"
            signing_wait = "wait_for_signing_keychain"
            policy_tool = "get_signing_keychain_policy"
            if build:
                probe = "wait_for_build_identity" if identity_wait else "get_build_signing_status"
                if default_build:
                    probe = "wait_for_default_build_review" if build_review else "get_default_build_signing_status"
                    if identity_wait:
                        probe = "wait_for_default_build_identity"
                elif build_review:
                    probe = "wait_for_build_review"
                if build_review:
                    assert call(37, probe, {"seconds": 5})["isError"]
                assert set(tools) == {probe}
                assert tools[probe]["annotations"]["readOnlyHint"] is True
                assert tools[probe]["inputSchema"]["additionalProperties"] is False
                assert call(40, probe, {"path": "PRIVATE_CANARY"})["isError"]
                assert call(41, probe, {"target": "ios"})["isError"]
                if identity_wait:
                    assert call(38, probe, {"seconds": 10})["isError"]
                    if default_build:
                        assert "No screen check" in tools[probe]["description"]
                    else:
                        assert os.environ.get("DEVKEY_FIXTURE_WAIT") == "empty-file" and codex
                        print("Waiting for empty signing file", flush=True)
                check = call(42, probe, {})
                assert not check.get("isError")
                expected = os.environ.get("DEVKEY_FIXTURE_STATUS", "invalid")
                report = json.loads(check["content"][0]["text"])
                if default_build:
                    assert report.pop("keychainSource") == "defaultFile"
                    state = report["signingKeychain"]
                    assert state in ("locked","unlocked","invalid","unavailable")
                    if identity_wait:
                        assert report == dict(target=build, wait="invalidLabel", signingKeychain="unavailable",
                                              identity="notChecked", signingTested=False, resumeAllowed=False)
                    elif build_review:
                        assert report == dict(target=build, wait="invalidLabel", screen="unknown",
                                              screenLockObserved=False, keychainLockObserved=False,
                                              signingKeychain="unavailable", identity="notChecked",
                                              signingTested=False, uiTested=False, resumeAllowed=False)
                    else:
                        assert report["screen"] in ("locked","unknown","noLockSignal")
                        assert report == dict(target=build, screen=report["screen"], signingKeychain=state,
                                              identity="invalidLabel" if state == "unlocked" else "notChecked",
                                              signingTested=False, uiTested=False, resumeAllowed=False)
                    assert call(43, probe, {})["isError"]
                    print("Verified default-file Codex scope without identity lookup", probe)
                    sys.exit(0)
                if build_review:
                    screen = os.environ["DEVKEY_FIXTURE_SCREEN"]
                    stable = screen == "noLockSignal"
                    wanted = dict(target=build, wait="stable" if stable else "interrupted",
                                  screen=screen if stable else "unknown", screenLockObserved=screen == "locked",
                                  keychainLockObserved=False, signingKeychain="unlocked" if stable else "unavailable",
                                  identity="missing" if stable else "notChecked",
                                  signingTested=False, uiTested=False, resumeAllowed=False)
                    if not stable:
                        wanted["interruption"] = "consoleUnavailable" if screen == "unknown" else "keychainUnavailable"
                    assert report == wanted
                    if check.get("structuredContent") is not None:
                        assert check["structuredContent"] == wanted
                    assert call(43, probe, {})["isError"]
                    print("Verified single combined build review through Codex", report["wait"])
                    sys.exit(0)
                if identity_wait:
                    assert report == dict(target=build, wait="stable", signingKeychain="unlocked",
                                          identity="missing", signingTested=False, resumeAllowed=False)
                    if check.get("structuredContent") is not None:
                        assert check["structuredContent"] == report
                    assert call(43, probe, {})["isError"]
                    print("Verified one identity lookup after wait through Codex")
                    sys.exit(0)
                assert report["screen"] in ("locked", "noLockSignal", "unknown")
                assert report == {
                    "target": build, "screen": report["screen"], "signingKeychain": expected,
                    "identity": "missing" if expected == "unlocked" else "notChecked",
                    "signingTested": False, "uiTested": False, "resumeAllowed": False}
                if not codex or check.get("structuredContent") is not None:
                    assert report == check["structuredContent"]
                assert call(43, probe, {})["isError"]
                print("Verified combined signing diagnosis and no replay", build, expected,
                      "via Codex" if codex else "via stdio")
                sys.exit(0)
            if default_watch or default_review or cycle:
                if cycle:
                    name = "observe_default_lock_cycle" if default_cycle else "observe_signing_lock_cycle"
                else:
                    name = "watch_default_keychain" if default_watch else "wait_for_default_review"
                assert set(tools) == {name}
                spec = tools[name]
                assert spec["annotations"]["readOnlyHint"] is True
                assert spec["inputSchema"]["additionalProperties"] is False
                assert spec["inputSchema"]["required"] == ["seconds"]
                props = spec["inputSchema"]["properties"]
                if default_watch:
                    assert "recheck" not in props
                else:
                    assert props["recheck"]["type"] == "boolean"
                assert call(38, name, {"seconds": 19, "recheck": True})["isError"]
                assert call(39, name, {"seconds": 22, "recheck": 1})["isError"]
                for i, args in enumerate([{}, {"seconds": 9}, {"seconds": 301},
                                          {"seconds": 10, "path": "PRIVATE_CANARY"}], 40):
                    assert call(i, name, args)["isError"]
                if not codex:
                    for i, other in enumerate([reader, "get_screen_status", signing_tool,
                                               "watch_signing_keychain", "wait_for_signing_review"], 46):
                        assert call(i, other, {"seconds": 10})["isError"]
                recheck = default_review or signing_cycle
                result = call(60, name, {"seconds": 22, "recheck": True} if recheck else {"seconds": 10})
                assert call(61, name, {"seconds": 10})["isError"]
                if mac:
                    report = json.loads(result["content"][0]["text"])
                    assert report["resumeAllowed"] is report["signingTested"] is report["uiTested"] is False
                    if recheck:
                        assert report["recheckSeconds"] == 15 and "recheckStartedMs" in report
                        if report["event"] == "reviewRequired":
                            assert 2000 <= report["recheckStartedMs"] <= report["lastSample"]["elapsedMs"] - 15000
                    else:
                        assert "recheckSeconds" not in report
                    allowed = {"interrupted", "timeout", "keychainLocked" if default_watch else "reviewRequired"}
                    if cycle:
                        # Hosted runners must not manufacture a lock/unlock sequence.
                        allowed = {"interrupted", "timeout", "baselineRequired"}
                        assert report["keychainAtFirstReturn"] is None
                        assert report["screenRelocked"] is False
                        assert type(report["keychainLockedWithScreen"]) is bool
                    assert report["event"] in allowed
                    if default_review or cycle:
                        assert bool(result.get("isError")) == (report["event"] != "reviewRequired")
                    sample = report["lastSample"]
                    if sample is not None:
                        field = "signingKeychain" if signing_cycle else "defaultFileKeychain"
                        assert set(sample) == {"screen", field, "elapsedMs"}
                        if signing_cycle:
                            assert sample[field] == "invalid"
                        else:
                            assert sample[field] in ("unlocked", "locked", "unavailable")
                    if report["event"] == "reviewRequired":
                        assert sample["screen"] == "noLockSignal" and sample["defaultFileKeychain"] == "unlocked"
                        assert sample["elapsedMs"] >= 2000
                else:
                    assert result["isError"] and "Apple Silicon Mac" in result["content"][0]["text"]
                print("Verified isolated", name, "via", "Codex" if codex else "stdio")
                sys.exit(0)
            if file_watch or review:
                name = "wait_for_signing_review" if review else "watch_signing_keychain"
                assert set(tools) == {name}
                assert tools[name]["annotations"]["readOnlyHint"] is True
                assert tools[name]["inputSchema"]["required"] == ["seconds"]
                assert tools[name]["inputSchema"]["additionalProperties"] is False
                for i, args in enumerate([{}, {"seconds": 9}, {"seconds": 301},
                                          {"seconds": 10, "path": "PRIVATE_CANARY"}], 40):
                    assert call(i, name, args)["isError"]
                if not codex:
                    for i, other in enumerate([reader, "get_screen_status", signing_tool, signing_wait], 46):
                        assert call(i, other, {})["isError"]
                expected = os.environ.get("DEVKEY_FIXTURE_STATUS", "invalid")
                if review:
                    if mac:
                        screen_check = subprocess.run([tool, "screen-status"], env=env,
                                                      capture_output=True, check=True, timeout=5)
                        screen_state = json.loads(screen_check.stdout)["screen"]
                    check = call(60, name, {"seconds": 10})
                    assert call(61, name, {"seconds": 10})["isError"]
                    if not mac:
                        assert check["isError"] and "Apple Silicon Mac" in check["content"][0]["text"]
                        print("Verified unsupported signing review via", "Codex" if codex else "stdio")
                        sys.exit(0)
                    report = json.loads(check["content"][0]["text"])
                    if not codex or check.get("structuredContent") is not None:
                        assert report == check["structuredContent"]
                    sample = report["lastSample"]
                    if screen_state == "unknown":
                        assert sample is None and report["firstScreenLockMs"] is None
                        event = "interrupted"
                    else:
                        event = ("reviewRequired" if expected == "unlocked" and screen_state == "noLockSignal"
                                 else "timeout")
                        assert sample == dict(screen=screen_state, signingKeychain=expected,
                                              elapsedMs=sample["elapsedMs"])
                        assert 2000 <= sample["elapsedMs"] < 10000
                        first = report["firstScreenLockMs"]
                        assert (first is None if screen_state == "noLockSignal"
                                else 0 <= first <= sample["elapsedMs"])
                    assert bool(check.get("isError")) == (event != "reviewRequired")
                    assert report == dict(event=event, firstScreenLockMs=report["firstScreenLockMs"],
                                          lastSample=sample, keychainLockObserved=bool(sample and expected == "locked"),
                                          resumeAllowed=False, signingTested=False, uiTested=False)
                    print("Verified signing review via", "Codex" if codex else "stdio", expected, event)
                    sys.exit(0)
                if mac and not codex and expected == "unlocked":
                    # Wait until a real watch is pending on the empty fixture.
                    print(json.dumps(dict(jsonrpc="2.0", id=55, method="tools/call",
                                          params=dict(name=name, arguments={"seconds": 20}))),
                          file=proc.stdin, flush=True)
                    pending = call(56, name, {"seconds": 10})
                    assert pending["isError"] and "已有等待" in pending["content"][0]["text"]
                    rpc(None, "notifications/cancelled", {"requestId": 55})
                    cancelled = call(57, name, {"seconds": 10})
                    assert cancelled["isError"] and "已使用" in cancelled["content"][0]["text"]
                    assert rpc(58, "ping", {}) == {}
                    print("Verified signing watch cancellation without reuse")
                    sys.exit(0)
                check = call(60, name, {"seconds": 10})
                if mac:
                    assert not check.get("isError")
                    report = json.loads(check["content"][0]["text"])
                    sample = report["lastSample"]
                    assert sample["screen"] in ("unknown", "locked", "noLockSignal")
                    assert sample == dict(screen=sample["screen"], signingKeychain=expected,
                                          elapsedMs=sample["elapsedMs"])
                    assert 0 <= sample["elapsedMs"] < 10000
                    first = report["firstScreenLockMs"]
                    assert first is None or 0 <= first <= sample["elapsedMs"]
                    event = {"locked": "keychainLocked", "unlocked": "timeout", "invalid": "interrupted"}[expected]
                    assert report == dict(event=event, firstScreenLockMs=first, lastSample=sample,
                                          resumeAllowed=False, signingTested=False, uiTested=False)
                    if not codex or check.get("structuredContent") is not None:
                        assert report == check["structuredContent"]
                    assert call(61, name, {"seconds": 10})["isError"]
                else:
                    assert check["isError"] and "Apple Silicon Mac" in check["content"][0]["text"]
                print("Verified isolated signing watch via", "Codex" if codex else "stdio", expected if mac else "unsupported")
                sys.exit(0)
            if policy:
                assert set(tools) == {policy_tool}
                assert tools[policy_tool]["annotations"]["readOnlyHint"] is True
                assert tools[policy_tool]["inputSchema"]["additionalProperties"] is False
                assert call(40, policy_tool, {"path": "PRIVATE_CANARY"})["isError"]
                assert call(41, policy_tool, {"lockOnSleep": False})["isError"]
                if not codex:
                    for n, other in enumerate([reader, "get_screen_status", signing_tool, signing_wait], 42):
                        assert call(n, other, {})["isError"]
                check = call(46, policy_tool, {})
                if mac:
                    expected = os.environ.get("DEVKEY_FIXTURE_STATUS", "invalid")
                    known = expected == "unlocked"
                    assert not check.get("isError")
                    report = json.loads(check["content"][0]["text"])
                    assert report == {"signingKeychain": expected, "policyChecked": known,
                                      "lockOnSleep": True if known else None,
                                      "idleLockEnabled": True if known else None,
                                      "idleLockSeconds": 3671 if known else None,
                                      "signingTested": False, "resumeAllowed": False}
                    if not codex or check.get("structuredContent") is not None:
                        assert report == check["structuredContent"]
                else:
                    assert check["isError"] and "Apple Silicon Mac" in check["content"][0]["text"]
                print("Verified isolated signing policy via", "Codex" if codex else "stdio")
                sys.exit(0)
            if not codex:
                assert call(40, policy_tool, {})["isError"]
            expected_tools = {reader, "wait_for_lock_clear"}
            if watch:
                expected_tools.add(event_tool)
            assert set(tools) == expected_tools | ({signing_tool, signing_wait} if signing else set())
            if watch:
                assert tools[event_tool]["inputSchema"]["required"] == ["seconds"]
                assert call(51, event_tool, {"seconds": 10})["isError"]
                assert call(52, event_tool, {"seconds": 10, "command": "PRIVATE_CANARY"})["isError"]
            elif not codex:
                assert call(53, event_tool, {"seconds": 10})["isError"]
            if signing:
                assert call(20, signing_wait, {"seconds": 10})["isError"]
                assert call(21, signing_wait, {"seconds": 10, "path": "PRIVATE_CANARY"})["isError"]
                assert call(7, signing_tool, {"path": "PRIVATE_CANARY"})["isError"]
                check = call(8, signing_tool, {})
                if mac:
                    assert not check.get("isError")
                    expected = os.environ.get("DEVKEY_FIXTURE_STATUS", "invalid")
                    report = json.loads(check["content"][0]["text"])
                    assert report == {"signingKeychain": expected, "signingTested": False}, expected
                    if os.environ.get("DEVKEY_FIXTURE_WAIT") == "empty-file":
                        assert codex and expected == "locked"
                        # Only the parent controls the disposable empty file.
                        print("Waiting for empty fixture", flush=True)
                        result = call(22, signing_wait, {"seconds": 20})
                        assert not result.get("isError")
                        assert json.loads(result["content"][0]["text"]) == {
                            "signingKeychain": "unlocked", "signingTested": False, "resumeAllowed": False}
                        assert call(23, signing_wait, {"seconds": 10})["isError"]
                        print("Verified one signing wait via Codex")
                    elif expected != "locked":
                        assert call(22, signing_wait, {"seconds": 10})["isError"]
                    print("Verified signing metadata via Codex" if codex else "Verified signing metadata via stdio", expected)
                else:
                    assert check["isError"]
            elif not codex:
                assert call(7, signing_tool, {})["isError"]
                assert call(20, signing_wait, {"seconds": 10})["isError"]
            if screen:
                assert "keychain" not in json.dumps(tools).lower()
                if not codex:
                    assert call(9, "get_desktop_status", {})["isError"]
                for number, arg in enumerate(["command", "host"], start=10):
                    assert call(number, reader, {arg: "PRIVATE_CANARY"})["isError"]
            for item in tools.values():
                assert item["inputSchema"]["additionalProperties"] is False
                assert item["annotations"]["readOnlyHint"] is True
            assert call(4, "wait_for_lock_clear", {"seconds": 10})["isError"]
            assert call(5, reader, {"path": "PRIVATE_CANARY"})["isError"]
            result = call(6, reader, {})
            if mac:
                assert not result.get("isError")
                v = json.loads(result["content"][0]["text"])
                if not codex or result.get("structuredContent") is not None:
                    assert v == result["structuredContent"]
                assert v["screen"] in ("unknown", "locked", "noLockSignal")
                if screen:
                    check_screen(v)
                    if watch:
                        if v["screen"] == "noLockSignal":
                            # On a hosted Mac with an observable console, wait for
                            # at most ten seconds. Never lock the runner.
                            event = call(54, event_tool, {"seconds": 10})
                            assert not event.get("isError")
                            report = json.loads(event["content"][0]["text"])
                            assert report["event"] in ("lockObserved", "interrupted", "timeout")
                            assert set(report) == {"event", "lockObserved", "uiTested", "resumeAllowed"}
                            assert report["uiTested"] is False and report["resumeAllowed"] is False
                            assert isinstance(report["lockObserved"], bool)
                            if report["event"] == "lockObserved":
                                assert report["lockObserved"]
                            print("Observed hosted Mac interruption result", report["event"])
                        assert call(55, event_tool, {"seconds": 10})["isError"]
                        second = call(18, reader, {})
                        assert not second.get("isError")
                        check_screen(json.loads(second["content"][0]["text"]), first=False)
                else:
                    assert set(v) == {"screen", "defaultFileKeychain", "uiTested", "signingTested"}
                    assert v["defaultFileKeychain"] in ("unknown", "locked", "unlocked")
                    assert v["uiTested"] is False and v["signingTested"] is False
            else:
                assert result["isError"] and "Apple Silicon Mac" in result["content"][0]["text"]
            if screen and codex:
                status_b = rpc(15, "mcpServerStatus/list", dict(serverName="devkey_screen_b", detail="toolsAndAuthOnly"))
                tools_b = next(s for s in status_b["data"] if s["name"] == "devkey_screen_b")["tools"]
                assert set(tools_b) == expected_tools
                if watch:
                    assert call(56, event_tool, {"seconds": 10}, "devkey_screen_b")["isError"]
                    print("Verified separate screen interruption waits on two Codex connections.")
                # No wait on B may rely on A's status.
                assert call(16, "wait_for_lock_clear", {"seconds": 10}, "devkey_screen_b")["isError"]
                read_b = call(17, reader, {}, "devkey_screen_b")
                if mac:
                    assert not read_b.get("isError")
                    view = json.loads(read_b["content"][0]["text"])
                    assert view["screen"] in ("unknown", "locked", "noLockSignal")
                    check_screen(view)
                else:
                    assert read_b["isError"]
                print("Verified two screen-only MCP servers on one Codex host.")
        finally:
            proc.stdin.close()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
signal.alarm(0)
print("Verified", "screen-watch" if watch else "screen-only" if screen else "four" if signing else "two", "read-only desktop tools and platform checks via", "Codex" if codex else "stdio")
