"""Use synthetic local observers and an isolated Codex. No real SSH, desktop or model."""
import json
import os
from pathlib import Path
import runpy
import shutil
import signal
import subprocess
import sys
import time

assert __debug__
signal.alarm(150)
program = Path(sys.argv[1]).resolve(strict=True)
codex = "--codex" in sys.argv[2:]
fixture = runpy.run_path(str(Path(__file__).with_name("codex-fixture.py")))["fixture"]
source = Path(__file__).with_name("check-ui-wait.py").read_text()
wait = "wait_for_ui_review"
recheck = "recheck_ui_after_return"
continuous = "observe_ui_return"
cycle = "observe_ui_lock_cycle"


def helper(directory, case):
    (directory / "case").write_text(case)
    tool = directory / "devkey-lock-check"
    tool.write_text(f"#!{sys.executable} -I\n" + source)
    tool.chmod(0o700)


def pair_test():
    with fixture() as root:
        for case in ["stable", "gap", "late", "bad", "clear", "relock", "fresh", "lost", "slow",
                     "early-relock", "delayed-lock"]:
            (root / case).mkdir()
            helper(root / case, case)
        test = "ui_mcp::pair_review_uses_both_original_pipes_or_stops"
        result = subprocess.run(["cargo", "test", "--locked", "--offline", "--manifest-path",
                                 "integrations/ui-checkpoints/Cargo.toml", "--example",
                                 "devkey-ui-rehearse", "--", "--ignored", "--exact", test],
                                env={**os.environ, "DEVKEY_UI_FIXTURE": str(root)}, timeout=65,
                                text=True, stdout=subprocess.PIPE)
        assert result.returncode == 0, result.stdout
        assert f"test {test} ... ok" in result.stdout
    print("Verified joint MCP wait, relock during peer startup, transient second lock, missing coverage and bad peer with two synthetic processes.")


def check(root, case, name=wait, shared=False):
    tool = root / program.name
    shutil.copyfile(program, tool)
    tool.chmod(0o700)
    helper(root, case)
    home = root / "codex"
    home.mkdir(mode=0o700)
    env = dict(HOME=str(root), PATH=os.environ["PATH"], CODEX_HOME=str(home),
               DEVKEY_WAIT_CANARY="private", NO_COLOR="1")
    mode = {recheck: "mcp-recheck-local", wait: "mcp-wait-local",
            continuous: "mcp-return-local", cycle: "mcp-cycle-local"}[name]
    if shared:
        mode = "mcp-review-local"
    other = wait if name == recheck else recheck
    command = [tool, mode]
    if codex:
        (home / "config.toml").write_text(f'''model_provider = "devkey-test"
[model_providers.devkey-test]
name = "No model requests"
base_url = "http://127.0.0.1:1/v1"
wire_api = "responses"
supports_websockets = false

[mcp_servers.devkey_ui]
command = {json.dumps(str(tool))}
args = ["{mode}"]
tool_timeout_sec = 135
''')
        command = ["codex", "app-server", "--stdio"]
    with subprocess.Popen(command, cwd=root, env=env, text=True, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE) as proc:
        def rpc(i, method, params, *, send_only=False, duplicate=False):
            msg = dict(method=method, params=params)
            if not codex:
                msg["jsonrpc"] = "2.0"
            if i is not None:
                msg["id"] = i
            line = json.dumps(msg)
            if duplicate:
                line = line.replace('"scope": "local"', '"scope":"pair","scope":"local"')
            print(line, file=proc.stdin, flush=True)
            if i is None or send_only:
                return
            for line in proc.stdout:
                reply = json.loads(line)
                if not codex:
                    assert reply.get("id") == i, reply
                if reply.get("id") == i and "method" not in reply:
                    assert "error" not in reply and "PRIVATE" not in line, method
                    return reply["result"]
            raise RuntimeError(method)

        def call(i, args, tool_name=name, **kw):
            if codex:
                return rpc(i, "mcpServer/tool/call", dict(threadId=thread, server="devkey_ui",
                                                          tool=tool_name, arguments=args))
            return rpc(i, "tools/call", dict(name=tool_name, arguments=args), **kw)

        try:
            args = {"scope": "local"}
            info = dict(name="devkey_test", version="0.1.0")
            if codex:
                rpc(1, "initialize", dict(clientInfo=info, capabilities={"experimentalApi": True}))
                rpc(None, "initialized", {})
                status = rpc(2, "mcpServerStatus/list", dict(serverName="devkey_ui", detail="toolsAndAuthOnly"))
                tools = next(s for s in status["data"] if s["name"] == "devkey_ui")["tools"]
                thread = rpc(3, "thread/start", dict(ephemeral=True, cwd=str(root), sandbox="read-only",
                                                      approvalPolicy="never"))["thread"]["id"]
            else:
                rpc(1, "initialize", dict(clientInfo=info, protocolVersion="2025-06-18", capabilities={}))
                assert call(2, args)["isError"]
                rpc(None, "notifications/initialized", {})
                tools = {t["name"]: t for t in rpc(3, "tools/list", {})["tools"]}
                assert call(4, args, duplicate=True)["isError"]
                assert call(10, args, "unknown" if shared else other)["isError"]
            assert set(tools) == ({wait, recheck} if shared else {name})
            if shared:
                assert call(16, {"scope": "pair"}, other)["isError"]
                assert all("share one call" in item["description"] for item in tools.values())
            schema = tools[name]["inputSchema"]
            assert schema["properties"]["scope"]["enum"] == ["local"]
            assert schema["required"] == ["scope"] and schema["additionalProperties"] is False
            assert tools[name]["annotations"]["readOnlyHint"] is True
            for i, bad in enumerate([{}, {"scope": "pair"}, dict(args, command="PRIVATE"),
                                     dict(args, host="PRIVATE"), dict(args, seconds=600)], 5):
                assert call(i, bad)["isError"]
            assert not (root / "started").exists()
            if case == "cancel":
                call(11, args, send_only=True)
                for _ in range(100):
                    if (root / "started").exists():
                        break
                    time.sleep(.01)
                assert (root / "started").exists()
                assert call(12, args, other if shared else name)["isError"]
                rpc(None, "notifications/cancelled", {"requestId": 11})
                assert rpc(13, "ping", {}) == {}
                assert call(14, args, other if shared else name)["isError"]
                time.sleep(2.2)
                assert rpc(15, "ping", {}) == {}
                return
            result = call(11, args)
            if shared:
                assert call(17, args, other)["isError"]
            data = json.loads(result["content"][0]["text"])
            if name == cycle:
                expected = dict(scope="local", check="lockCycle", target="local", uiTested=False,
                                resumeAllowed=False, phase="verifyClear")
                assert (root / "once").is_file()
                if case == "cycle-pass":
                    assert not result.get("isError")
                    assert data == dict(expected, event="reviewRequired")
                else:
                    assert result["isError"]
                    assert data == dict(expected, event="lockObserved", reason="previouslyLocked", side="local")
                assert call(12, args)["isError"]
                return
            if name == continuous:
                assert data["scope"] == "local" and data["check"] == "continuousReturn"
                assert data["uiTested"] is False and data["resumeAllowed"] is False
                if case == "fresh":
                    assert data["event"] == "noInitialLock" and data["phase"] == "waiting"
                    assert result["isError"] and "waiting" not in data
                else:
                    assert data["phase"] == "verifyClear"
                    assert data["initial"] == dict(local="locked", second=None)
                    assert data["waiting"] == dict(lockObserved=dict(local=True, second=None),
                                                   relockObserved=dict(local=False, second=None))
                    if case == "stable":
                        assert not result.get("isError") and data["event"] == "reviewRequired"
                    else:
                        assert result["isError"] and data["event"] == "lockObserved"
                        assert data["side"] == "local" and data["reason"] == "previouslyLocked"
                assert call(12, args)["isError"]
                return
            if name == recheck:
                expected = dict(scope="local", check="afterReturn", uiTested=False, resumeAllowed=False)
                if case == "fresh":
                    assert not result.get("isError")
                    assert data == dict(expected, event="reviewRequired")
                else:
                    assert result["isError"]
                    assert data == dict(expected, event="lockObserved", reason="previouslyLocked", side="local")
                assert call(12, args)["isError"]
                return
            assert not result.get("isError")
            assert data == dict(event="reviewRequired", scope="local", uiTested=False, resumeAllowed=False,
                                initial=dict(local="locked", second=None),
                                lockObserved=dict(local=True, second=None),
                                relockObserved=dict(local=case == "relock", second=None))
            assert call(12, args)["isError"]
        finally:
            proc.stdin.close()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


if not codex:
    with fixture() as root:
        check(root, "cancel", cycle)
    with fixture() as root:
        tool = root / program.name
        shutil.copyfile(program, tool)
        tool.chmod(0o700)
        helper(root, "cycle-relock")
        result = subprocess.run([tool, "cycle-local"], capture_output=True, timeout=12)
        assert result.returncode == 2
        rows = [json.loads(line) for line in result.stdout.splitlines()]
        fields = dict(scope="local", target="local", check="lockCycle", uiTested=False, resumeAllowed=False)
        assert rows[:-1] == [dict(fields, phase=p, event="observing") for p in
                             ("baseline", "waitingForLock", "waitingForReturn", "verifyClear")]
        assert rows[-1] == dict(fields, event="lockObserved", phase="verifyClear", side="local",
                                reason="previouslyLocked")
    pair_test()
    with fixture() as root:
        check(root, "cancel", shared=True)
    with fixture() as root:
        check(root, "cancel")
    with fixture() as root:
        check(root, "cancel", recheck)
    with fixture() as root:
        check(root, "cancel", continuous)
with fixture() as root:
    check(root, "cycle-pass" if codex else "cycle-relock", cycle)
print("Verified supervised lock cycle via", "Codex" if codex else "stdio")
for case in ("fresh", "relock", "stable"):
    with fixture() as root:
        check(root, case, continuous)
print("Verified continuous return and stop on relock via", "Codex" if codex else "stdio")
for case in ("fresh", "late"):
    with fixture() as root:
        check(root, case, recheck)
print("Verified one-shot post-return check and transient relock via", "Codex" if codex else "stdio")
with fixture() as root:
    check(root, "stable")
with fixture() as root:
    check(root, "relock")
print("Verified per-side relock history after a clear interval via", "Codex" if codex else "stdio")
print("Verified one-shot UI review, scope and argument restrictions via", "Codex" if codex else "stdio")

for case, name in [("stable", wait), ("late", recheck)]:
    with fixture() as root:
        check(root, case, name, shared=True)
print("Verified shared wait and recheck budget via", "Codex" if codex else "stdio")
