"""Keep the private parent owned until late Codex cache writes settle."""
from contextlib import contextmanager
import errno
from pathlib import Path
import shutil
import tempfile
import time


def clean_fixture(home):
    # During shutdown Codex can add cache entries or remove a Git .keep
    # between enumeration and unlink. Retry only this private subtree
    # while its temporary parent is still owned, never the MCP check.
    for attempt in range(6):
        try:
            shutil.rmtree(home)
            return
        except OSError as error:
            if error.errno not in (errno.ENOTEMPTY, errno.ENOENT) or attempt == 5:
                raise
            time.sleep(0.05 * (attempt + 1))


@contextmanager
def fixture(**options):
    with tempfile.TemporaryDirectory(**options) as folder:
        home = Path(folder).resolve() / "h"
        home.mkdir(mode=0o700)
        try:
            yield home
        finally:
            clean_fixture(home)
