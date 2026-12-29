"""Example for a trusted DevKey binary and a short, cancellable asyncio test.

Keep the original MCP session alive. Always perform finish/recovery checks
separately. Never retry automatically, even when the result is unavailable.
"""
import asyncio
import json
import os
import re
from contextlib import suppress
from pathlib import Path

_UUID = r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}"


class RoundStopped(Exception):
    """No confirmed result. Requests may already have been sent."""


def _object(pairs):
    if len(dict(pairs)) != len(pairs):
        raise RoundStopped("duplicate event field")
    return dict(pairs)


def _event(raw, event, operation, preview, seconds, watch_id=None):
    try:
        data = json.loads(raw.decode("ascii"), object_pairs_hook=_object)
    except (ValueError, RecursionError):
        raise RoundStopped("missing or malformed event") from None
    if not raw.endswith(b"\n") or not isinstance(data, dict):
        raise RoundStopped("invalid event")
    if watch_id is None:
        watch_id = data.get("watchId")
    if (not isinstance(watch_id, str) or not re.fullmatch(_UUID, watch_id)
            or type(data.get("seconds")) is not int or data.get("preview") is not preview
            or data != dict(event=event, operation=operation, preview=preview,
                            seconds=seconds, watchId=watch_id)):
        raise RoundStopped("unexpected event")
    return watch_id


async def watch_round(helper: Path, operation: str, pin: str, seconds: int,
                      test, *, preview_home):
    """Pass an absolute preview_home Path or explicitly pass None for --system.

    test is a zero-argument async function. It must yield, honor cancellation
    and finish its own I/O. Do not detach work or launch external commands.
    """
    preview = preview_home is not None
    if (not helper.is_absolute() or (preview and not preview_home.is_absolute())
            or not re.fullmatch(r"network\.(dns|http|https|socks|vpn)", operation)
            or not re.fullmatch("nr1-" + _UUID, pin)
            or type(seconds) is not int or not 1 <= seconds < 300):
        raise ValueError("invalid network watch parameters")
    env = {"PATH": "/usr/bin:/bin", "HOME": str(Path.home())}
    if preview:
        env["DEVKEY_HOME"] = os.fspath(preview_home)
    args = [] if preview else ["--system"]
    pipe = asyncio.subprocess.PIPE
    proc = await asyncio.create_subprocess_exec(
        os.fspath(helper), *args, "watch-network-round", operation, str(seconds),
        env=env, stdin=pipe, stdout=pipe, stderr=asyncio.subprocess.DEVNULL, limit=1024)
    workers = []
    try:
        proc.stdin.write((pin + "\n").encode("ascii"))
        ready = await asyncio.wait_for(proc.stdout.readline(), 12)
        watch_id = _event(ready, "ready", operation, preview, seconds)
        first = asyncio.create_task(proc.stdout.read(1))
        workers.append(first)
        action = asyncio.create_task(test())
        workers.append(action)
        done, _ = await asyncio.wait(workers, timeout=seconds,
                                     return_when=asyncio.FIRST_COMPLETED)
        if first.done() or action not in done or proc.returncode is not None:
            raise RoundStopped("watch ended during test")
        value = action.result()

        async def finish():
            proc.stdin.write(f"done {watch_id}\n".encode("ascii"))
            await proc.stdin.drain()
            proc.stdin.close()
            line = (await first) + (await proc.stdout.readline())
            _event(line, "checked", operation, preview, seconds, watch_id)
            if await proc.stdout.read(1) or await proc.wait() != 0:
                raise RoundStopped("unconfirmed final status")

        await asyncio.wait_for(finish(), 12)
        return value
    finally:
        proc.stdin.close()
        for task in workers:
            task.cancel()
        if proc.returncode is None:
            with suppress(ProcessLookupError):
                proc.kill()
        await proc.wait()
        await asyncio.gather(*workers, return_exceptions=True)
