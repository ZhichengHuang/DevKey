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


OUTPUTS = ("build/index.js", "build/index_bg.wasm", "build/package.json")


def check(file, source, revision, rebuilt=None):
    source = Path(source)
    assert re.fullmatch("[a-f0-9]{40}", revision)
    expected = {name: (source / "edge" / name).read_bytes() for name in (
        "check-live.cjs", "LIVE.md", "review-spent.sql", "account-ticket.sql", "wrangler.live.example.toml",
        "wrangler.live-registry.example.toml", "wrangler.status.example.toml",
        "README.md", "PHONE.md", "STREAM.md", "check.cjs", "check-window.cjs", "check-phone.cjs", "check-stream.cjs",
        "wrangler.asc.example.toml", "ASC.md", "check-asc.cjs", "check-asc-phone.cjs", "wrangler.asc-phone.example.toml",
        "wrangler.stream.example.toml", "wrangler.realtime.example.toml", "REALTIME.md", "check-realtime.cjs",
        "wrangler.example.toml", "wrangler.phone.example.toml", "migrations/0001_phone.sql",
        "wrangler.pool.example.toml", "POOL.md", "check-pool.cjs", "check-cooldown.cjs",
        "wrangler.registry.example.toml", "check-registry.cjs", "REGISTRY.md", "pool-migrations/0001_pool.sql",
    )}
    expected["LICENSE"] = (source / "LICENSE").read_bytes()
    expected["REVISION"] = (revision + "\n").encode()
    namespaces = set()
    hosts = set()
    for name in ("wrangler.example.toml", "wrangler.phone.example.toml", "wrangler.stream.example.toml", "wrangler.realtime.example.toml", "wrangler.pool.example.toml", "wrangler.registry.example.toml",
                 "wrangler.live.example.toml", "wrangler.live-registry.example.toml", "wrangler.status.example.toml", "wrangler.asc.example.toml", "wrangler.asc-phone.example.toml"):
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
        if name in {"wrangler.pool.example.toml", "wrangler.registry.example.toml"}:
            registry = name == "wrangler.registry.example.toml"
            assert variables["GATEWAY_HOST"] not in hosts
            assert variables["POOL_ORIGIN"] == "test" and variables["POOL_ALLOW_PAID"] == "false"
            assert variables["POOL_COOLDOWN"] == "off"
            pins = {"POOL_ISSUER_ED25519", "POOL_SIGNER_ED25519"}
            pins.update({"POOL_REGISTRY_ID", "POOL_MINIMUM_AT_MS"} if registry else {"POOL_DOCUMENT_SHA256"})
            assert set(variables) == pins | {"CATALOG_STATE", "GATEWAY_HOST", "ENVIRONMENT",
                                             "PROVIDER", "POOL_ORIGIN", "POOL_ALLOW_PAID", "POOL_COOLDOWN"}
            assert len({variables[p] for p in pins}) == len(pins)
            assert all(variables[p].startswith("REPLACE_WITH_") for p in pins)
            assert {r["name"] for r in config["ratelimits"]} == {"INGRESS_LIMIT", "CATALOG_LIMIT"}
            kv = config["kv_namespaces"]
            assert len(kv) == len({k["id"] for k in kv}) == (1 if registry else 2)
            assert all(k["id"].startswith("REPLACE_WITH_") for k in kv)
            if registry:
                assert kv[0]["binding"] == "REVOCATIONS"
                assert config["d1_databases"] == [{
                    "binding": "POOL_DB", "database_name": "devkey-pool-registry",
                    "database_id": "REPLACE_WITH_ISOLATED_POOL_DATABASE_ID",
                    "migrations_dir": "pool-migrations",
                }]
            else:
                assert "d1_databases" not in config
                assert {k["binding"] for k in kv} == {"REVOCATIONS", "POOL_STORE"}
        if name in {"wrangler.status.example.toml", "wrangler.live.example.toml", "wrangler.live-registry.example.toml"}:
            public = {"main", "name", "compatibility_date", "workers_dev", "preview_urls", "vars"}
            common = {"CATALOG_STATE", "ACCOUNT_SITE", "GATEWAY_HOST", "ENVIRONMENT", "PROVIDER", "POOL_ISSUER_ED25519"}
            assert variables["ACCOUNT_SITE"] == "https://accounts.example.com"
            assert variables["POOL_ISSUER_ED25519"] == "REPLACE_WITH_VERIFIED_GRANT_PUBLIC_KEY"
            if name == "wrangler.status.example.toml":
                assert set(config) == public | {"d1_databases"} and set(variables) == common
                assert config["name"] == "devkey-private-status"
                assert config["d1_databases"] == [{"binding": "ACCOUNT_DB", "database_name": "devkey-accounts",
                    "database_id": "REPLACE_WITH_VERIFIED_ACCOUNT_DATABASE_ID"}]
                assert variables["GATEWAY_HOST"] == "live.example.com"
            else:
                registry = name == "wrangler.live-registry.example.toml"
                assert variables["GATEWAY_HOST"] not in hosts
                assert set(config) == public | {"services", "ratelimits", "d1_databases" if registry else "kv_namespaces"}
                assert config["services"] == [{"binding": "GRANT_STATUS", "service": "devkey-private-status"}]
                assert {r["name"] for r in config["ratelimits"]} == {"CATALOG_LIMIT", "INGRESS_LIMIT"}
                pins = {"POOL_SIGNER_ED25519"} | ({"POOL_REGISTRY_ID","POOL_MINIMUM_AT_MS"} if registry else {"POOL_DOCUMENT_SHA256"})
                assert set(variables) == common | pins | {"POOL_COOLDOWN","POOL_ALLOW_PAID","POOL_ORIGIN"}
                assert variables["POOL_COOLDOWN"] == "off" and variables["POOL_ORIGIN"] == "test"
                assert variables["POOL_ALLOW_PAID"] == "false"
                assert all(variables[k].startswith("REPLACE_WITH_") for k in pins)
                assert len({variables[k] for k in pins | {"POOL_ISSUER_ED25519"}}) == len(pins)+1
                if registry:
                    assert config["d1_databases"] == [{"binding": "POOL_DB", "database_name": "devkey-live-registry",
                        "database_id": "REPLACE_WITH_ISOLATED_POOL_DATABASE_ID", "migrations_dir": "pool-migrations"}]
                else:
                    assert config["kv_namespaces"] == [{"binding":"POOL_STORE", "id":"REPLACE_WITH_ISOLATED_POOL_ID"}]
        if name == "wrangler.asc-phone.example.toml":
            assert set(config) == {"main", "name", "compatibility_date", "workers_dev", "preview_urls",
                                   "vars", "ratelimits", "d1_databases"}
            assert variables["GATEWAY_HOST"] not in hosts
            assert variables == {
                "CATALOG_STATE": "disabled", "GATEWAY_HOST": "asc-phone.example.com", "ENVIRONMENT": "demo",
                "ASC_APP_ID": "REPLACE_WITH_APPLE_APP_ID", "ASC_BUNDLE_ID": "REPLACE_WITH_EXACT_BUNDLE_ID",
            }
            assert config["d1_databases"] == [{"binding": "PHONE_DB", "database_name": "devkey-asc-phone",
                "database_id": "REPLACE_WITH_ISOLATED_D1_ID", "migrations_dir": "migrations"}]
            assert {r["name"] for r in config["ratelimits"]} == {"INGRESS_LIMIT", "ASC_LIMIT"}
        if name == "wrangler.asc.example.toml":
            assert set(config) == {"main", "name", "compatibility_date", "workers_dev", "preview_urls",
                                   "vars", "ratelimits", "kv_namespaces"}
            assert variables["GATEWAY_HOST"] not in hosts
            assert variables == {
                "CATALOG_STATE": "disabled", "GATEWAY_HOST": "asc.example.com", "ENVIRONMENT": "demo",
                "ASC_APP_ID": "REPLACE_WITH_APPLE_APP_ID", "ASC_BUNDLE_ID": "REPLACE_WITH_EXACT_BUNDLE_ID",
                "ASC_ISSUER_ED25519": "REPLACE_WITH_VERIFIED_ASC_GRANT_PUBLIC_KEY",
            }
            assert config["kv_namespaces"] == [{"binding":"REVOCATIONS", "id":"REPLACE_WITH_ISOLATED_KV_ID"}]
            assert {r["name"] for r in config["ratelimits"]} == {"INGRESS_LIMIT", "ASC_LIMIT"}
        hosts.add(variables["GATEWAY_HOST"])
        for counter in config.get("ratelimits", []):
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
        files = set(expected) | set(OUTPUTS)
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
        if rebuilt is not None:
            build = Path(rebuilt) / "build"
            assert build.is_dir() and not build.is_symlink()
            for name in OUTPUTS:
                local = Path(rebuilt) / name
                assert not local.is_symlink() and local.is_file()
                assert local.stat().st_size == z.getinfo(name).file_size, name
                assert local.read_bytes() == z.read(name), name


def test_rebuilt(file, source, revision, rebuilt):
    # A different executable can come with its own perfectly valid manifest.
    # Verify that only the independent rebuild rejects these substitutions.
    with zipfile.ZipFile(file) as z:
        for swapped in OUTPUTS:
            changed = z.read(swapped)
            changed = changed[:-1] + bytes([changed[-1] ^ 1])
            blob = io.BytesIO()
            with zipfile.ZipFile(blob, "w") as out:
                manifest = []
                for entry in z.infolist():
                    name = entry.filename
                    if name == "SHA256SUMS":
                        continue
                    data = changed if name == swapped else z.read(name)
                    manifest.append(hashlib.sha256(data).hexdigest() + "  " + name + "\n")
                    out.writestr(copy.copy(entry), data)
                out.writestr(copy.copy(z.getinfo("SHA256SUMS")), "".join(manifest))
            check(blob, source, revision)
            try:
                check(blob, source, revision, rebuilt)
            except AssertionError as exc:
                assert exc.args == (swapped,)
                continue
            raise AssertionError("accepted a different Worker file " + swapped)


def negative_checks(file, source, revision):
    with zipfile.ZipFile(file) as z:
        for bad in ("asc","status","binding","live-index","omit", "extra", "duplicate", "cooldown", "registry", "migration", "pool", "realtime", "sql", "wasm", "mode", "manifest", "revision"):
            blob = io.BytesIO()
            with zipfile.ZipFile(blob, "w") as out:
                for original in z.infolist():
                    item = copy.copy(original)
                    data = z.read(original)
                    if bad == "status" and item.filename == "wrangler.status.example.toml":
                        data = data.replace(b"workers_dev = false", b"workers_dev = true")
                    if bad == "binding" and item.filename == "wrangler.live-registry.example.toml":
                        data = data.replace(b"devkey-private-status", b"another-worker")
                    if bad == "live-index" and item.filename == "account-ticket.sql":
                        data = data.replace(b"(ticket)", b"(owner)")
                    if bad == "omit" and item.filename == "PHONE.md":
                        continue
                    if bad == "cooldown" and item.filename in {"wrangler.pool.example.toml", "wrangler.registry.example.toml"}:
                        data = data.replace(b'POOL_COOLDOWN = "off"', b'POOL_COOLDOWN = "isolate"')
                    if bad == "registry" and item.filename == "wrangler.registry.example.toml":
                        data = data.replace(b"disabled", b"pool-registry")
                    if bad == "migration" and item.filename == "pool-migrations/0001_pool.sql":
                        continue
                    if bad == "pool" and item.filename == "wrangler.pool.example.toml":
                        data = data.replace(b'POOL_ALLOW_PAID = "false"', b'POOL_ALLOW_PAID = "true"')
                    if bad == "asc" and item.filename == "wrangler.asc.example.toml":
                        data = data.replace(b"disabled", b"asc-app")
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
    negative_checks(*sys.argv[1:4])
    if len(sys.argv) == 5:
        test_rebuilt(*sys.argv[1:])
        print("Verified all three rebuilt Worker files and rejected three rehashed substitutions.")
    print("Verified gateway archive, inactive configurations, migration and approval test sources.")
