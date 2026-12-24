"""Reassemble a trusted DevKey preview from its exact four Actions archives."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import zipfile


COMPONENTS = (
    ("check", "DevKey-Mac.zip", "DevKey-macOS-arm64-preview"),
    ("phone", "DevKey-Simulator.zip", "DevKey-iOS-simulator"),
    ("edge", "DevKey-edge.zip", "DevKey-edge"),
    ("accounts", "DevKey-accounts.zip", "DevKey-accounts"),
)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def verified_copy(source, dest, digest):
    # The assembler reads only our private copies, including after a cache swap.
    h = hashlib.sha256()
    with source.open("rb") as src, dest.open("xb") as out:
        while chunk := src.read(1024 * 1024):
            h.update(chunk)
            out.write(chunk)
    require(h.hexdigest() == digest, f"SHA-256 mismatch for {source.name}")


def records(archive, repo, head):
    require(re.fullmatch(r"[A-Za-z0-9-]+/[A-Za-z0-9_][A-Za-z0-9_.-]*", repo), "invalid repository")
    with zipfile.ZipFile(archive) as z:
        entries = [e for e in z.infolist() if e.filename == "DevKey/BUILDS"]
        require(len(entries) == 1 and entries[0].file_size <= 4096, "missing, oversized or duplicate BUILDS")
        rows = z.read(entries[0]).decode("ascii").split("\n")
    require(len(rows) == 6 and rows[0] == f"source {head}" and rows[-1] == "",
            "BUILDS does not match this checkout or record count")
    pins = {}
    for (workflow, name, prefix), row in zip(COMPONENTS, rows[1:5]):
        pattern = (re.escape(name) + r" ([a-f0-9]{40}) https://github\.com/" + re.escape(repo)
                   + r"/actions/runs/([1-9][0-9]{0,19}) sha256:([a-f0-9]{64})")
        match = re.fullmatch(pattern, row)
        require(match, f"invalid BUILDS record for {workflow}")
        sha, run, digest = match.groups()
        pins[workflow] = (sha, run, digest, f"{prefix}-{sha}")
    return pins


def download(repo, run, name, sha, digest, dest):
    # Never visit a URL from the archive. Run numbers and the repository are
    # validated separately and the API hostname cannot be supplied by the kit.
    api = ["gh", "api", "--hostname", "github.com"]
    root = f"repos/{repo}/actions"
    info = json.loads(subprocess.check_output(
        api + [f"{root}/runs/{run}/artifacts?per_page=100"], timeout=60, stderr=subprocess.DEVNULL))
    matches = []
    for item in info["artifacts"]:
        build = item.get("workflow_run") or {}
        if (item.get("name") == name and item.get("expired") is False
                and item.get("digest") == "sha256:" + digest and build.get("id") == int(run)
                and build.get("head_sha") == sha and build.get("head_branch") == "main"
                and build.get("repository_id") == build.get("head_repository_id")
                and type(build.get("repository_id")) is int and build["repository_id"] > 0):
            matches.append(item["id"])
    require(len(matches) == 1 and type(matches[0]) is int and matches[0] > 0,
            f"missing, expired or ambiguous artifact for {name} in run {run}")
    # Redirect errors can contain a signed storage URL. Never log it or
    # publish unverified content as a cache entry.
    with tempfile.TemporaryDirectory(dir=dest.parent) as partial:
        file = Path(partial) / dest.name
        with file.open("xb") as out:
            subprocess.run(api + [f"{root}/artifacts/{matches[0]}/zip"], stdout=out,
                           stderr=subprocess.DEVNULL, timeout=180, check=True)
        verified = Path(partial) / "verified"
        verified_copy(file, verified, digest)
        os.link(verified, dest)


def reproduce(args, temp):
    require(re.fullmatch("[a-f0-9]{64}", args.sha256), "expected the independently verified kit SHA-256")
    require(args.kit.is_file(), "expected a local DevKey-preview-kit.zip")
    head = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
    archive = temp / "original.zip"
    verified_copy(args.kit, archive, args.sha256)
    pins = records(archive, args.repository, head)
    inputs = temp / "kit-inputs"
    inputs.mkdir()
    if args.download:
        args.cache.mkdir(mode=0o700)
    for workflow, (sha, run, digest, name) in pins.items():
        cached = args.cache / f"{workflow}.zip"
        if args.download:
            try:
                download(args.repository, run, name, sha, digest, cached)
            except subprocess.SubprocessError:
                raise ValueError(f"GitHub download failed for {workflow} in run {run}. "
                                 "Check gh sign-in, Actions read access and artifact storage access.") from None
        require(cached.is_file() and not cached.is_symlink(), f"expected regular file {cached}")
        verified_copy(cached, inputs / cached.name, digest)
        (inputs / f"{workflow}.pin").write_text(f"{run} {sha} sha256:{digest}\n")
        print(f"Verified {workflow} from run {run} at {sha}", flush=True)
    env = dict(PATH=os.environ["PATH"], HOME=str(temp), LC_ALL="C", GIT_NO_LAZY_FETCH="1",
               RUNNER_TEMP=str(temp), GITHUB_REPOSITORY=args.repository, GITHUB_SHA=head)
    subprocess.run(["bash", ".github/kit/assemble.sh", "--reproduce"], env=env, check=True)
    rebuilt = temp / "output/DevKey-preview-kit.zip"
    subprocess.run(["cmp", "--", archive, rebuilt], check=True)
    print(f"Reproduced DevKey-preview-kit.zip byte-for-byte at {head} ({args.sha256})")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kit", type=Path, help="verified inner DevKey-preview-kit.zip")
    parser.add_argument("sha256", help="digest from the trusted assembly job log")
    parser.add_argument("cache", type=Path, help="directory of original GitHub artifact ZIPs")
    parser.add_argument("--download", action="store_true", help="use gh to populate a new cache")
    parser.add_argument("--repository", default="ZhichengHuang/DevKey", help="trusted GitHub OWNER/REPO")
    args = parser.parse_args()
    try:
        with tempfile.TemporaryDirectory() as temp:
            reproduce(args, Path(temp))
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError, zipfile.BadZipFile) as e:
        sys.exit(f"Cannot reproduce kit: {e}")


if __name__ == "__main__":
    main()
