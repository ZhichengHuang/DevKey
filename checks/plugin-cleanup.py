"""Fault injection for the temporary Codex HOME. No user files or processes."""
import errno
from pathlib import Path
import runpy
import shutil
import tempfile
from unittest.mock import patch


def verify():
    helpers = runpy.run_path(str(Path(__file__).resolve().parents[1] / ".github/kit/codex-fixture.py"))
    clean = helpers["clean_fixture"]
    real_remove = shutil.rmtree
    with tempfile.TemporaryDirectory() as parent:
        root = Path(parent)
        neighbor = root / "sentinel"
        neighbor.write_bytes(b"unchanged")
        # Failure inside an MCP check must not repeat or disappear on cleanup.
        count = 0

        def late_write(path, *args, **kwargs):
            nonlocal count
            if Path(path).name == "h":
                count += 1
                if count == 1:
                    (path / "plugins").mkdir()
                    raise OSError(errno.ENOTEMPTY, "late plugin cache")
            return real_remove(path, *args, **kwargs)

        with patch("shutil.rmtree", late_write):
            try:
                with helpers["fixture"](dir=root) as private:
                    assert private.parent.parent == root.resolve()
                    raise RuntimeError("MCP error")
            except RuntimeError as error:
                assert str(error) == "MCP error"
            else:
                raise AssertionError("lost MCP failure")
        assert count == 2 and list(root.iterdir()) == [neighbor]

        for code, failures, expected_calls, success in [
            (errno.ENOTEMPTY, 0, 1, True),
            (errno.ENOTEMPTY, 1, 2, True),
            (errno.ENOTEMPTY, 5, 6, True),
            (errno.ENOTEMPTY, 6, 6, False),
            (errno.ENOENT, 1, 2, True),
            (errno.ENOENT, 5, 6, True),
            (errno.ENOENT, 6, 6, False),
            (errno.EACCES, 1, 1, False),
            (errno.EIO, 1, 1, False),
        ]:
            home = root / "h"
            plugins = home / "codex" / "plugins"
            plugins.mkdir(parents=True)
            (plugins / "sentinel").symlink_to(neighbor)
            calls = []

            def remove(path):
                assert path == home
                calls.append(path)
                if len(calls) <= failures:
                    marker = plugins / f"pack-{len(calls)}.keep"
                    marker.touch()
                    if code == errno.ENOENT:
                        marker.unlink()
                    raise OSError(code, "simulated cleanup error")
                real_remove(path)

            with patch("shutil.rmtree", remove), patch("time.sleep") as sleep:
                try:
                    clean(home)
                    assert success
                except OSError as error:
                    assert not success and error.errno == code
                assert len(calls) == expected_calls and sleep.call_count == len(calls) - 1
            assert neighbor.read_bytes() == b"unchanged" and home.exists() != success
            if home.exists():
                real_remove(home)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled.")
    verify()
    print("Verified nine plugin cleanup cases with bounded retries and error propagation. Verified failed MCP check is never retried.")
