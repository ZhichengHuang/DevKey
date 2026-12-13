"""Validate the independent gateway archive as data without extracting it."""
import copy
import hashlib
import io
import warnings
from pathlib import Path
import re
import stat
import sys
import tomllib
import zipfile


def check(file, source, revision):
    source = Path(source)
    assert re.fullmatch("[a-f0-9]{40}", revision)
    expected = {name: (source / "edge" / name).read_bytes() for name in (
        "README.md", "PHONE.md", "STREAM.md", "check.cjs", "check-phone.cjs", "check-stream.cjs",
        "wrangler.stream.example.toml", "wrangler.realtime.example.toml", "REALTIME.md", "check-realtime.cjs",
        "wrangler.example.toml", "wrangler.phone.example.toml", "migrations/0001_phone.sql",
    )}
    expected["LICENSE"] = (source / "LICENSE").read_bytes()
    expected["REVISION"] = (revision + "\n").encode()
    namespaces = set()
    hosts = set()
    for name in ("wrangler.example.toml", "wrangler.phone.example.toml", "wrangler.stream.example.toml", "wrangler.realtime.example.toml"):
        config = tomllib.loads(expected[name].decode("utf-8"))
        assert config["main"] == "build/index.js" and "routes" not in config and "route" not in config
        assert config["workers_dev"] is config["preview_urls"] is False
        variables = config["vars"]
        assert variables["CATALOG_STATE"] == "disabled"
        assert not any(k.endswith("_API_KEY") for k in variables)
        if name in {"wrangler.stream.example.toml", "wrangler.realtime.example.toml"}:
            assert variables["GATEWAY_HOST"] not in hosts
            assert len(config["ratelimits"]) == 2
            assert {k["binding"] for k in config["kv_namespaces"]} == {"REVOCATIONS"}
            assert set(variables) == {"GATEWAY_HOST", "ENVIRONMENT", "CATALOG_STATE"} | (
                {"STREAM_ISSUER_ED25519", "CHAT_MODEL"} if name == "wrangler.stream.example.toml"
                else {"REALTIME_ISSUER_ED25519", "REALTIME_MODEL"})
        hosts.add(variables["GATEWAY_HOST"])
        for counter in config["ratelimits"]:
            namespace = counter["namespace_id"]
            assert namespace not in namespaces
            namespaces.add(namespace)
        if name == "wrangler.realtime.example.toml":
            assert variables["REALTIME_ISSUER_ED25519"].startswith("REPLACE_WITH_")
            assert variables["REALTIME_MODEL"] == "example-realtime"
            assert {r["name"] for r in config["ratelimits"]} == {"INGRESS_LIMIT", "REALTIME_LIMIT"}
        if name == "wrangler.stream.example.toml":
            assert variables["STREAM_ISSUER_ED25519"].startswith("REPLACE_WITH_")
            assert "ISSUER_ED25519" not in variables and variables["CHAT_MODEL"] == "example-text"
            assert {r["name"] for r in config["ratelimits"]} == {"INGRESS_LIMIT", "CHAT_LIMIT"}
        for line in (b'CATALOG_STATE = "disabled"', b'workers_dev = false', b'preview_urls = false'):
            assert expected[name].splitlines().count(line) == 1
    with zipfile.ZipFile(file) as z:
        files = set(expected) | {"build/index.js", "build/index_bg.wasm", "build/package.json"}
        assert sorted(z.namelist()) == sorted(files | {"SHA256SUMS"})
        for item in z.infolist():
            assert 0 < item.file_size <= 4 * 1024 * 1024
            assert stat.S_ISREG(item.external_attr >> 16)
            assert not (item.external_attr >> 16 & 0o111)
        for name, data in expected.items():
            assert z.read(name) == data, name
        assert z.read("build/index_bg.wasm").startswith(b"\x00asm\x01\0\0\0")
        manifest = sorted(hashlib.sha256(z.read(name)).hexdigest() + "  " + name for name in files)
        assert sorted(z.read("SHA256SUMS").decode("ascii").splitlines()) == manifest


def negative_checks(file, source, revision):
    with zipfile.ZipFile(file) as z:
        for bad in ("omit", "extra", "duplicate", "realtime", "sql", "wasm", "mode", "manifest", "revision"):
            blob = io.BytesIO()
            with zipfile.ZipFile(blob, "w") as out:
                for original in z.infolist():
                    item = copy.copy(original)
                    data = z.read(original)
                    if bad == "omit" and item.filename == "PHONE.md":
                        continue
                    if bad == "realtime" and item.filename == "wrangler.realtime.example.toml":
                        data = data.replace(b"disabled", b"realtime-text")
                    if bad == "sql" and item.filename.endswith(".sql"):
                        data += b"\n"
                    if bad == "manifest" and item.filename == "SHA256SUMS":
                        data += b"\n"
                    if bad == "mode" and item.filename == "build/index.js":
                        item.external_attr = 0o120777 << 16
                    if bad == "wasm" and item.filename == "build/index_bg.wasm":
                        data = b"bad"
                    out.writestr(item, data)
                if bad == "extra":
                    out.writestr("../test", b"bad")
                if bad == "duplicate":
                    with warnings.catch_warnings():
                        warnings.simplefilter("ignore", UserWarning)
                        out.writestr("REVISION", revision.encode() + b"\n")
            try:
                check(blob, source, revision if bad != "revision" else "0" * 40)
            except AssertionError:
                continue
            raise AssertionError("accepted invalid archive " + bad)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Python assertions required")
    check(*sys.argv[1:])
    negative_checks(*sys.argv[1:])
    print("Verified gateway archive, inactive configurations, migration and approval test sources.")
