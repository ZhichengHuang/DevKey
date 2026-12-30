"""Build a Linux client from HEAD in two independent homes and compare releases."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import tarfile
import tempfile
import zipfile

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("output", type=Path, help="new directory for the verified ZIP and SHA256SUMS")
parser.add_argument("--offline", action="store_true", help="require cached Cargo dependencies")
args = parser.parse_args()
if not __debug__ or sys.version_info < (3, 12) or sys.platform != "linux" or platform.machine() != "x86_64" or os.geteuid() == 0:
    sys.exit("Use Python 3.12 or newer without -O as a regular user on Linux x86_64.")
if args.output.exists() or args.output.is_symlink():
    sys.exit("Choose a new output directory.")
repo = Path(__file__).resolve().parents[1]
env = dict(PATH=os.environ["PATH"], HOME=str(Path.home()), LC_ALL="C",
           CARGO_HOME=str(Path(os.environ.get("CARGO_HOME", Path.home()/".cargo")).resolve()),
           RUSTUP_HOME=str(Path(os.environ.get("RUSTUP_HOME", Path.home()/".rustup")).resolve()),
           CARGO_INCREMENTAL="0", CARGO_PROFILE_DEV_DEBUG="0",
           GIT_CONFIG_NOSYSTEM="1", GIT_NO_REPLACE_OBJECTS="1", GIT_TERMINAL_PROMPT="0")
if args.offline:
    env["CARGO_NET_OFFLINE"] = "true"


def run(*cmd, cwd=repo, stdin=None, home=None):
    ctx = env if home is None else dict(env, HOME=str(home))
    return subprocess.run(cmd, cwd=cwd, env=ctx, input=stdin, stdout=subprocess.PIPE, check=True).stdout


def digest(data):
    return hashlib.sha256(data).hexdigest()


def sums(files):
    return "".join(f"{digest(b)}  {n}\n" for n, b in sorted(files.items())).encode()


def package(source, binary, revision, versions):
    files = {"devkey-grant": binary, "REVISION": (revision+"\n").encode(),
             "LICENSE": (source/"LICENSE").read_bytes(),
             "GRANT.md": (source/"deploy/grant/README.md").read_bytes(),
             "REVIEWED.md": (source/"deploy/grant/REVIEWED.md").read_bytes(),
             "TEAM.md": (source/"deploy/grant/TEAM.md").read_bytes(),
             "README.md": (source/"docs/linux-grant.md").read_bytes(),
             "BUILD.json": json.dumps(versions, indent=2, sort_keys=True).encode()+b"\n"}
    files["SHA256SUMS"] = sums(files)
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w") as archive:
        for name, data in sorted(files.items()):
            info = zipfile.ZipInfo(name)
            info.create_system = 3
            info.external_attr = (0o100755 if name == "devkey-grant" else 0o100644) << 16
            # Stored entries don't depend on the host's deflate version.
            archive.writestr(info, data)
    return out.getvalue()


def native_tools(target):
    # Read the markers actually present in the ELF. The default system
    # linker may differ from the one rustc chose. Do not publish raw
    # .comment records, distribution descriptions or host paths.
    markers = run("readelf", "-W", "-p", ".comment", target).decode(errors="replace")
    try:
        release = platform.freedesktop_os_release()
    except OSError:
        release = {}

    def field(name, pattern):
        value = release.get(name, "")
        return value if re.fullmatch(pattern, value) else None

    def versions(prefix):
        return sorted(set(re.findall(prefix + r"([0-9]+(?:[.][0-9]+){1,3})\b", markers)))

    libc = os.confstr("CS_GNU_LIBC_VERSION") if "CS_GNU_LIBC_VERSION" in os.confstr_names else None
    return {
        "distribution": field("ID", r"[a-z0-9._-]{1,36}"),
        "release": field("VERSION_ID", r"[0-9]{1,8}(?:[.][0-9]{1,8}){0,3}"),
        "hostGlibc": libc[6:] if libc and re.fullmatch(r"glibc [0-9]+[.][0-9]+", libc) else None,
        "elfGcc": versions(r"GCC: (?:[(][^()\n]*[)] )?"),
        "elfClang": versions(r"clang version "),
        "elfLld": versions(r"Linker: LLD "),
    }


def build(source, home, installer, slot, revision):
    home.mkdir(mode=0o700)
    run("bash", installer, "--offline", repo, home=home, cwd=source)
    target = home/slot/"devkey-grant"
    assert target.is_file() and not target.is_symlink() and target.stat().st_mode & 0o777 == 0o700
    data = target.read_bytes()
    assert data[:6] == b"\x7fELF\x02\x01" and data[18:20] == b"\x3e\x00"
    for forbidden in [os.fsencode(home.parent), os.fsencode(repo), os.fsencode(env["CARGO_HOME"]),
                      b"DEVKEY_GRANT_TEST_", b"only_synthetic_secret"]:
        assert forbidden not in data, "A build path or test fixture occurred in the executable."
    elf = run("readelf", "--version-info", target).decode()
    glibc = max(re.findall(r"GLIBC_([0-9.]+)", elf), key=lambda v: tuple(map(int, v.split("."))))
    versions = {"rustc": run("rustc", "-V").decode().strip(), "cargo": run("cargo", "-V").decode().strip(),
                "arch": "linux-x86_64", "highestGlibcSymbol": glibc, "revision": revision,
                "nativeTools": native_tools(target),
                "sha256": digest(data), "lockSha256": digest((source/"deploy/grant/Cargo.lock").read_bytes())}
    return package(source, data, revision, versions)


revision = run("git", "rev-parse", "--verify", "HEAD^{commit}").decode().strip()
assert re.fullmatch("[0-9a-f]{40}", revision)
with tempfile.TemporaryDirectory(prefix="devkey-publish-") as tmp:
    work = Path(tmp).resolve()
    source = work/"source"
    raw = run("git", "archive", revision, "cloud", "protocol/src/details.rs", "deploy/grant", "edge/review-spent.sql",
              "LICENSE", "checks/cloud-mcp.py", ".github/kit/check-cloud-setup.py", "docs/linux-grant.md")
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:") as archive:
        archive.extractall(source, filter="data")
    # Generate the exact same installer that cloud-setup gives to a user.
    bootstrap = work/"bootstrap"
    run("cargo", "build", "--locked", "--target-dir", bootstrap, "--manifest-path",
        "deploy/grant/Cargo.toml", cwd=source)
    env["CARGO_NET_OFFLINE"] = "true"
    route = {"site": "https://accounts.example.org",
             "target": {"gateway": "catalog.example.org", "provider": "openai", "environment": "demo",
                        "issuer": "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo"}}
    plan = json.loads(run(bootstrap/"debug/devkey-grant", "cloud-setup", "--platform", "generic",
                          "--ref", revision, "--json", stdin=json.dumps(route).encode(), cwd=source))
    installer = work/"install.sh"
    installer.write_text(plan["script"])
    assert plan["directory"] == f".devkey-cloud/{revision}-{plan['resource']}"
    first, second = (build(source, work/name, installer, plan["directory"], revision)
                     for name in ("a", "an independent home with spaces"))
    if first != second:
        sys.exit("The two installations produced different archives. Refusing publication.")
    unpacked = work/"unpacked"
    unpacked.mkdir()
    with zipfile.ZipFile(io.BytesIO(first)) as archive:
        assert archive.testzip() is None and len(set(archive.namelist())) == len(archive.namelist()) == 9
        for member in archive.infolist():
            assert Path(member.filename).name == member.filename
            path = unpacked/member.filename
            path.write_bytes(archive.read(member))
            path.chmod((member.external_attr >> 16) & 0o777)
    run("sha256sum", "-c", "SHA256SUMS", cwd=unpacked)
    assert (unpacked/"REVISION").read_text().strip() == revision
    recorded = json.loads((unpacked/"BUILD.json").read_bytes())
    assert recorded["nativeTools"] == native_tools(unpacked/"devkey-grant")
    assert recorded["sha256"] == digest((unpacked/"devkey-grant").read_bytes())
    print("Verified Linux build metadata", json.dumps(recorded["nativeTools"], sort_keys=True))
    print(run(sys.executable, "-I", source/".github/kit/check-cloud-setup.py",
              "--client", unpacked/"devkey-grant", cwd=unpacked).decode().strip())
    print(run(sys.executable, "-I", source/"checks/cloud-mcp.py",
              unpacked/"devkey-grant", cwd=unpacked).decode().strip())
    name = "DevKey-Grant-Linux-x86_64.zip"
    args.output.mkdir(mode=0o700)
    (args.output/name).write_bytes(first)
    (args.output/"SHA256SUMS").write_bytes(sums({name: first}))
    print("Verified identical Linux archives across two fresh installation paths.")
    print(digest(first), name)
