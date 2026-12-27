"""Offline Worker scope checks, optionally with a trusted local Wrangler package."""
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
    names[env] = {name:config.name, required:config.secrets.required}
}
console.log(JSON.stringify(names))
"""


def check(helper, root, fmt, override, package):
    workers = {}
    config = {"name": "demo", "env": {}}
    lines = ['name = "demo"']
    args = ["scan", "--project", "--draft", "sample"]
    (root / ".dev.vars").write_text("ROOT_ONLY=fixture\n")
    for env, source in SCOPES.items():
        fields = ["COMMON", "ONLY_" + source.upper()]
        dest = ("custom-" if override else "demo-") + env
        workers[env] = dict(name=dest, required=fields)
        section = {"secrets": {"required": fields}}
        lines.append(f"[env.{env}]")
        if override:
            section["name"] = dest
            lines.append(f'name = "{dest}"')
        lines.append("secrets.required = " + json.dumps(fields))
        config["env"][env] = section
        args.extend(["--worker-env", env, dest])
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
        if success:
            assert not result.stderr
            return json.loads(result.stdout)
        assert not result.stdout

    draft = root / "shipkey.draft.json"
    active = root / "shipkey.json"
    for added in (2, 0):
        summary = run(*args)["targetReview"]["workerEnvironments"]
        assert len(summary) == len(SCOPES)
        assert all(row["added"] == added and row["detected"] == 2 for row in summary)
        data = draft.read_bytes()
        assert b"hidden-value" not in data
        result = json.loads(data)
        assert result["targets"] == {"cloudflare": {w["name"]: w["required"] for w in workers.values()}}
        assert result["devkeyWorkerEnvironments"] == {workers[k]["name"]: v for k, v in SCOPES.items()}
        if not added:
            assert active.read_bytes() == data
        else:
            assert not active.exists()
            draft.rename(active)
    for env, worker in workers.items():
        for source in SCOPES.values():
            run("vault", "target", source, "cloudflare", worker["name"], success=source == SCOPES[env])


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
    print("Verified 18 named Worker mappings and 54 source checks against",
          "Wrangler 4.173.1" if package else "fixed fixtures")
