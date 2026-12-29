"""Exercise the actual watch CLI and example on a local preview socket only."""
import asyncio
import json
import sys
import tempfile
import time
import uuid
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "devkey/examples"))
from devkey_round import RoundStopped, watch_round

HELPER = Path(sys.argv[1]).resolve(strict=True)
OP = "network.https"
PIN = "nr1-" + str(uuid.uuid4())


async def split_completion(home, extra):
    """A valid prefix may span writes. Only a complete frame and EOF count."""
    pipe = asyncio.subprocess.PIPE
    child = await asyncio.create_subprocess_exec(
        str(HELPER), "watch-network-round", OP, "10", stdin=pipe, stdout=pipe, stderr=pipe,
        env={"HOME": str(home), "DEVKEY_HOME": str(home)})
    try:
        child.stdin.write((PIN + "\n").encode())
        ready = json.loads(await child.stdout.readline())
        assert ready["event"] == "ready"
        for part in ("done ", ready["watchId"], "\n"):
            child.stdin.write(part.encode("ascii"))
            await child.stdin.drain()
            await asyncio.sleep(.03)
        if extra:
            # This byte must fail even when the writer holds the pipe open.
            child.stdin.write(b"x")
            assert await asyncio.wait_for(child.wait(), 4) != 0
        else:
            child.stdin.close()
            assert json.loads(await child.stdout.readline()) == dict(ready, event="checked")
            assert await child.wait() == 0
        assert not await child.stdout.read() and PIN.encode() not in await child.stderr.read()
    finally:
        child.stdin.close()
        if child.returncode is None:
            child.kill()
        await child.wait()


async def scenario(home, case):
    observations = []
    transitions = []
    closed = asyncio.Event()
    started = asyncio.Event()
    deadline = int(time.time()) + 60

    async def serve(reader, writer):
        try:
            while raw := await reader.readline():
                observations.append(json.loads(raw))
                ok = not (case == "revoke" and len(observations) > 1)
                until = deadline + int(case == "changed" and len(observations) > 1)
                result = dict(operation=OP, roundCheck=PIN, preview=True,
                              networkConfirmed=ok, until=until)
                writer.write((json.dumps({"result": result}) + "\n").encode())
                await writer.drain()
        except ConnectionError:
            # At the exact one-second deadline, the caller may win the
            # race with the helper's periodic readback and close its socket.
            if case != "timeout":
                raise
        finally:
            writer.close()
            closed.set()

    async def test():
        transitions.append("start")
        started.set()
        try:
            if case in ("cancel", "revoke", "timeout"):
                await asyncio.Event().wait()
            if case == "error":
                raise ArithmeticError
            transitions.append("result")
            return 42
        finally:
            transitions.append("cleanup")

    def run():
        return watch_round(HELPER, OP, PIN, 1 if case == "timeout" else 10,
                           test, preview_home=home)

    if case == "offline":
        try:
            await run()
        except RoundStopped:
            assert not transitions
            return
        raise AssertionError("offline success")

    server = await asyncio.start_unix_server(serve, path=str(home / "control.sock"))
    async with server:
        if case in ("split", "trailing"):
            await split_completion(home, case == "trailing")
            await closed.wait()
            assert observations
            return
        attempt = asyncio.create_task(run())
        if case == "cancel":
            await started.wait()
            attempt.cancel()
        try:
            value = await attempt
        except asyncio.CancelledError:
            assert case == "cancel"
        except ArithmeticError:
            assert case == "error"
        except RoundStopped:
            assert case in ("changed", "revoke", "timeout")
        else:
            assert case == "success" and value == 42
        await closed.wait()
    expected = ["start", "cleanup"]
    if case in ("success", "changed"):
        expected.insert(1, "result")
    assert transitions == expected
    assert len(observations) >= (2 if case in ("success", "changed", "revoke") else 1)
    assert all(req == dict(operation=OP, kind="check-network-round",
                           roundCheck=PIN, preview=True) for req in observations)


async def reject(home, payload, seconds="10"):
    pipe = asyncio.subprocess.PIPE
    p = await asyncio.create_subprocess_exec(
        str(HELPER), "watch-network-round", OP, seconds, stdin=pipe, stdout=pipe, stderr=pipe,
        env={"HOME": str(home), "DEVKEY_HOME": str(home)})
    out, err = await p.communicate(payload.encode())
    assert p.returncode != 0 and not out and PIN.encode() not in err


async def main():
    with tempfile.TemporaryDirectory(dir="/tmp") as tmp:
        home = Path(tmp)
        for case in ("offline", "success", "changed", "revoke", "cancel", "timeout", "error",
                     "split", "trailing"):
            await asyncio.wait_for(scenario(home, case), 15)
        await reject(home, PIN)
        await reject(home, PIN + "\n", "300")
        await reject(home, PIN + "\r\n")
    print("Network watch passed with asyncio and simulated local readbacks")


asyncio.run(main())
