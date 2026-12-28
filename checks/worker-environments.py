"""Offline Worker scope checks, optionally with a trusted local Wrangler package."""
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
from tempfile import TemporaryDirectory

SCOPES = {"development": "dev", "staging": "staging", "production": "prod"}
# This optional oracle loads only the explicitly selected Wrangler module.
# No deployment, credentials, Git, dev server or project script is involved.
ORACLE = """
const api = require(process.argv[1])
const names = {}
for (const env of process.argv.slice(3)) {
    const config = api.unstable_readConfig({config:process.argv[2], env}, {hideWarnings:true})
    names[env] = {name:config.name, required:config.secrets.required, account:config.account_id}
}
console.log(JSON.stringify(names))
"""


def check(helper, root, fmt, override, package):
    workers = {}
    account, alternate = "a" * 32, "b" * 32
    config = {"name": "demo", "account_id": account, "env": {}}
    lines = ['name = "demo"', f'account_id = "{account}"']
    identities = {}
    args = ["scan", "--project", "--draft", "sample"]
    (root / ".dev.vars").write_text("ROOT_ONLY=fixture\n")
    for env, source in SCOPES.items():
        fields = ["COMMON", "ONLY_" + source.upper()]
        dest = ("custom-" if override else "demo-") + env
        effective = alternate if env == "production" else account
        tag = "cde"[len(workers)] * 32
        identities[dest] = (effective, tag)
        workers[env] = dict(name=dest, required=fields, account=effective)
        section = {"secrets": {"required": fields}}
        lines.append(f"[env.{env}]")
        if effective != account:
            section["account_id"] = effective
            lines.append(f'account_id = "{effective}"')
        if override:
            section["name"] = dest
            lines.append(f'name = "{dest}"')
        lines.append("secrets.required = " + json.dumps(fields))
        config["env"][env] = section
        args.extend(["--worker-env", env, dest, "--worker-pin", effective, tag])
        (root / (".dev.vars." + env)).write_text("".join(f"{k}=hidden-value\n" for k in fields))
    path = root / ("wrangler." + fmt)
    text = json.dumps(config)
    if fmt == "toml":
        text = "\n".join(lines) + "\n"
    elif fmt == "jsonc":
        text = "// fixture\n" + text[:-1] + ", /* trailing */}"
    path.write_text(text)
    if package:
        node = Path(shutil.which("node")).resolve(strict=True)
        result = subprocess.run([node, "-e", ORACLE, package, path, *SCOPES],
                                env={"HOME": str(root), "WRANGLER_SEND_METRICS": "false"},
                                cwd=root, capture_output=True, stdin=subprocess.DEVNULL,
                                timeout=30, check=True)
        assert json.loads(result.stdout) == workers

    def run(*command, success=True):
        result = subprocess.run([helper, *command], env={}, cwd=root, timeout=15,
                                stdin=subprocess.DEVNULL, capture_output=True)
        assert (result.returncode == 0) == success, (fmt, command)
        for word in [b"hidden-value", b"COMMON", b"ONLY_", b"custom-", b"demo-"]:
            assert word not in result.stdout + result.stderr
        for pair in identities.values():
            assert all(value.encode() not in result.stdout + result.stderr for value in pair)
        if success:
            assert not result.stderr
            return json.loads(result.stdout)
        assert not result.stdout

    draft = root / "shipkey.draft.json"
    active = root / "shipkey.json"
    for pos, (name, (effective, tag)) in enumerate(identities.items()):
        bad = args.copy()
        bad[4 + 6 * pos + 4] = alternate if effective == account else account
        run(*bad, success=False)
        assert not draft.exists()
    for added in (2, 0):
        summary = run(*args)["targetReview"]["workerEnvironments"]
        assert len(summary) == len(SCOPES)
        assert all(row["workerIdentityBound"] for row in summary)
        assert all(row["added"] == added and row["detected"] == 2 for row in summary)
        data = draft.read_bytes()
        assert b"hidden-value" not in data
        result = json.loads(data)
        assert result["targets"] == {"cloudflare": {w["name"]: w["required"] for w in workers.values()}}
        assert result["devkeyWorkerIdentities"] == {
            name: hashlib.sha256(json.dumps(["devkey.worker.identity.v1", name, *pair],
                                           separators=(",", ":")).encode()).hexdigest()
            for name, pair in identities.items()
        }
        for pair in identities.values():
            assert all(value.encode() not in data for value in pair)
        assert result["devkeyWorkerEnvironments"] == {workers[k]["name"]: v for k, v in SCOPES.items()}
        if not added:
            assert active.read_bytes() == data
        else:
            assert not active.exists()
            draft.rename(active)
    for env, worker in workers.items():
        effective, tag = identities[worker["name"]]
        query = ["vault", "target", SCOPES[env], "cloudflare", worker["name"], "--worker-pin"]
        assert run(*query, effective, tag)["workerPinMatched"] is True
        run(*query, "f" * 32, tag, success=False)
        run(*query, effective, "f" * 32, success=False)
        for source in SCOPES.values():
            run("vault", "target", source, "cloudflare", worker["name"], success=source == SCOPES[env])


def subprojects(helper, root, override, package):
    # Deliberately reverse traversal order and use a parent and a child
    # config. The developer's real projects and account are never opened.
    (root / "package.json").write_text("{}")
    (root / ".dev.vars.production").write_text("DECOY=hidden-value\n")
    args = ["scan", "--project", "--draft", "sample"]
    expected, pins, counts = {}, {}, []
    for i, (folder, fmt) in enumerate([
        ("apps/site/api", "toml"), ("apps/site", "jsonc"), ("apps/other", "json")
    ]):
        path = root / folder
        path.mkdir(parents=True, exist_ok=True)
        service = f"private-{i}"
        config = {"name": service, "env": {}}
        lines = [f'name = "{service}"']
        workers = {}
        for env, source in (("production", "prod"), ("development", "dev")):
            dest = f"custom-{i}-{env}" if override else f"{service}-{env}"
            fields = [f"PRIVATE_{i}_{j}" for j in range(i + 1)]
            section = {"secrets": {"required": fields}}
            lines.append(f"[env.{env}]")
            if override:
                section["name"] = dest
                lines.append(f'name = "{dest}"')
            lines.append("secrets.required = " + json.dumps(fields))
            config["env"][env] = section
            workers[env] = dict(name=dest, required=fields)
            (path / (".dev.vars." + env)).write_text("".join(
                f"{k}=hidden-value\n" for k in fields))
            args.extend(["--worker-env-at", folder, env, dest])
            expected[dest] = fields
            pins[dest] = source
            counts.append(len(fields))
        target = path / ("wrangler." + fmt)
        if fmt == "toml":
            target.write_text("\n".join(lines) + "\n")
        else:
            target.write_text(("// fixture\n" if fmt == "jsonc" else "") + json.dumps(config))
        if package:
            result = subprocess.run(
                [Path(shutil.which("node")).resolve(strict=True), "-e", ORACLE, package, target, *workers],
                env={"HOME": str(root), "WRANGLER_SEND_METRICS": "false"},
                cwd=path, capture_output=True, stdin=subprocess.DEVNULL, timeout=30, check=True)
            assert json.loads(result.stdout) == workers
    draft = root / "shipkey.draft.json"
    active = root / "shipkey.json"
    for initial in (True, False):
        result = subprocess.run([helper, *args], env={}, cwd=root, timeout=15,
                                stdin=subprocess.DEVNULL, capture_output=True, check=True)
        assert not result.stderr
        assert not any(term in result.stdout for term in
                       [b"apps", b"private-", b"custom-", b"PRIVATE_", b"hidden-value"])
        report = json.loads(result.stdout)["targetReview"]["workerEnvironments"]
        assert [r["detected"] for r in report] == counts
        assert [r["added"] for r in report] == (counts if initial else [0] * len(counts))
        raw = draft.read_bytes()
        assert b"hidden-value" not in raw and b"apps/" not in raw
        data = json.loads(raw)
        assert data["targets"] == {"cloudflare": expected}
        assert data["devkeyWorkerEnvironments"] == pins
        if initial:
            assert not active.exists()
            draft.rename(active)
        else:
            assert active.read_bytes() == raw
    for dest, source in pins.items():
        for env in SCOPES.values():
            result = subprocess.run([helper, "vault", "target", env, "cloudflare", dest],
                                    env={}, cwd=root, timeout=15, stdin=subprocess.DEVNULL,
                                    capture_output=True)
            assert (result.returncode == 0) == (source == env)
            assert not any(word in result.stdout + result.stderr for word in
                           [b"hidden-value", b"PRIVATE_", dest.encode()])


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) not in (2, 3):
        sys.exit("python3 -I checks/worker-environments.py DEVKEY [WRANGLER_PACKAGE_DIRECTORY]")
    binary = Path(sys.argv[1]).resolve(strict=True)
    package = Path(sys.argv[2]).resolve(strict=True) if len(sys.argv) == 3 else None
    if package:
        manifest = json.loads((package / "package.json").read_bytes())
        if manifest["name"] != "wrangler" or manifest["version"] != "4.173.1":
            sys.exit("Expected a trusted local wrangler 4.173.1 installation.")
    for fmt in ("toml", "json", "jsonc"):
        for override in (True, False):
            with TemporaryDirectory() as path:
                check(binary, Path(path), fmt, override, package)
    print("Verified 18 Worker identity bindings and rejected 36 mismatched account or tag checks offline.")
    print("Verified 18 named Worker mappings and 54 source checks against",
          "Wrangler 4.173.1" if package else "fixed fixtures")
    for override in (True, False):
        with TemporaryDirectory() as path:
            subprojects(binary, Path(path), override, package)
    print("Verified 12 subproject mappings and 36 source checks against",
          "Wrangler 4.173.1" if package else "fixed fixtures")
