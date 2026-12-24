"""Exercise the pin reader with tiny offline fixtures. No GitHub credentials."""
import argparse
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import warnings
import zipfile

kit = runpy.run_path(str(Path(__file__).with_name("reproduce.py")))
repo = "demo/DevKey"
head = "a" * 40
old = "b" * 40
payload = b"fixture bytes"
digest = hashlib.sha256(payload).hexdigest()
name = f"DevKey-macOS-arm64-preview-{old}"
rows = [f"source {head}"] + [
    f"{dest} {old if num == 1 else head} https://github.com/{repo}/actions/runs/{num} sha256:{digest}"
    for num, (_, dest, _) in enumerate(kit["COMPONENTS"], 1)
]


class Pins(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.archive = self.base / "kit.zip"
        self.cached = self.base / "check.zip"

    def write_rows(self, lines, copies=1):
        with zipfile.ZipFile(self.archive, "w") as z, warnings.catch_warnings():
            warnings.simplefilter("ignore", UserWarning)
            for _ in range(copies):
                z.writestr("DevKey/BUILDS", "\n".join(lines) + "\n")

    def test_exact_records(self):
        self.write_rows(rows)
        pins = kit["records"](self.archive, repo, head)
        self.assertEqual(pins["check"], (old, "1", digest, name))
        self.assertEqual(pins["accounts"][0], head)
        for bad in (rows[:-1], rows + [""], [rows[0], rows[2], rows[1], *rows[3:]],
                    [rows[0], rows[2], *rows[2:]], [f"source {old}", *rows[1:]]):
            self.write_rows(bad)
            with self.assertRaises(ValueError):
                kit["records"](self.archive, repo, head)
        for before, after in [(repo, "fork/DevKey"), ("github.com", "github.com.invalid"),
                              ("runs/1", "runs/../1"), ("runs/1", "runs/0"),
                              ("sha256:", "x:"), (digest, digest.upper()), (old, head + "f")]:
            self.write_rows([rows[0], rows[1].replace(before, after), *rows[2:]])
            with self.assertRaises(ValueError):
                kit["records"](self.archive, repo, head)
        for lines, copies in ((rows, 2), (["A" * 4097], 1)):
            self.write_rows(lines, copies)
            with self.assertRaises(ValueError):
                kit["records"](self.archive, repo, head)

    def test_exact_download(self):
        record = dict(id=8, name=name, digest="sha256:" + digest, expired=False,
                      workflow_run=dict(id=1, head_sha=old, head_branch="main",
                                        repository_id=5, head_repository_id=5))

        def download(records, content=payload):
            def request(cmd, **kw):
                self.assertEqual(cmd[-1], "repos/demo/DevKey/actions/artifacts/8/zip")
                self.assertEqual(kw["stderr"], subprocess.DEVNULL)
                kw["stdout"].write(content)
            data = json.dumps({"artifacts": records})
            with patch.object(subprocess, "check_output", return_value=data) as query, \
                 patch.object(subprocess, "run", side_effect=request):
                kit["download"](repo, "1", name, old, digest, self.cached)
                self.assertEqual(query.call_args.args[0][-1], "repos/demo/DevKey/actions/runs/1/artifacts?per_page=100")

        for records in ([], [record, record], [dict(record, expired=True)], [dict(record, id="../8")],
                        [dict(record, digest="sha256:" + "0"*64)], [dict(record, name="other")],
                        [dict(record, workflow_run=None)]):
            with self.assertRaises(ValueError):
                download(records)
        for key, value in (("head_sha", head), ("head_branch", "dev"), ("id", 2), ("repository_id", 6)):
            with self.assertRaises(ValueError):
                download([dict(record, workflow_run={**record["workflow_run"], key: value})])
        with self.assertRaises(ValueError):
            download([record], b"modified")
        self.assertFalse(self.cached.exists())
        download([record])
        self.assertEqual(self.cached.read_bytes(), payload)
        with self.assertRaises(FileExistsError):
            download([record])

    def test_offline_does_not_fall_back_to_github(self):
        self.write_rows(rows)
        args = argparse.Namespace(kit=self.archive, repository=repo, cache=self.base,
                                  download=False, sha256=hashlib.sha256(self.archive.read_bytes()).hexdigest())
        with patch.object(subprocess, "check_output", return_value=head) as cmd, \
             patch.object(subprocess, "run", side_effect=AssertionError("unexpected command")):
            for mode in ("missing", "wrong", "symlink", "bad-kit", "existing"):
                folder = self.base / mode
                folder.mkdir()
                if mode == "wrong":
                    self.cached.write_bytes(b"wrong")
                if mode == "symlink":
                    self.cached.unlink()
                    self.cached.symlink_to(self.archive)
                if mode == "bad-kit":
                    self.archive.write_bytes(b"wrong")
                    args.download = True
                if mode == "existing":
                    self.write_rows(rows)
                    args.sha256 = hashlib.sha256(self.archive.read_bytes()).hexdigest()
                with self.assertRaises((ValueError, FileExistsError)):
                    kit["reproduce"](args, folder)
            self.assertTrue(all(c.args[0] == ["git", "rev-parse", "HEAD"] for c in cmd.call_args_list))


if __name__ == "__main__":
    unittest.main()
