"""Repeat the ShipKey 5f0f7d6 baseline using only isolated synthetic projects."""
import json
from pathlib import Path
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory


# Expected results captured from upstream scanWorkflows, scanWrangler,
# scanPackageJsons, inferPermissions, groupByProvider and mergeConfigs.
AWS = {
    "s3": "S3", "dynamodb": "DynamoDB", "ses": "SES", "sqs": "SQS",
    "sns": "SNS", "lambda": "Lambda", "secrets-manager": "Secrets Manager",
    "cloudfront": "CloudFront", "cognito-identity-provider": "Cognito",
    "ssm": "Systems Manager (SSM)",
}
BINDINGS = {
    "kv_namespaces": "Workers KV Storage: Edit", "r2_buckets": "R2 Storage: Edit",
    "d1_databases": "D1: Edit", "queues": "Queues: Edit",
    "analytics_engine_datasets": "Analytics Engine: Edit", "ai": "Workers AI: Run",
    "durable_objects": "Workers Scripts: Edit", "routes": "Zone > Workers Routes: Edit",
}
COMMANDS = {
    "pages deploy": "Cloudflare Pages: Edit", "pages publish": "Cloudflare Pages: Edit",
    "deploy": BINDINGS["durable_objects"], "publish": BINDINGS["durable_objects"],
    "r2 bucket list": BINDINGS["r2_buckets"], "kv key list": BINDINGS["kv_namespaces"],
    "kv:namespace list": BINDINGS["kv_namespaces"], "d1 list": BINDINGS["d1_databases"],
}
WORKFLOW = """jobs:
  demo:
    steps:
      - uses: cloudflare/wrangler-action@v3
        with:
          command: COMMAND
          apiToken: ${{ secrets.CLOUDFLARE_TOKEN }}
          key: ${{ secrets.OPENAI_DEMO || secrets.STRIPE_SAMPLE }}
          github: ${{ secrets.GITHUB_TOKEN }}
"""
CURRENT = {
    "project": "demo", "vault": "custom", "backend": "bitwarden",
    "providers": {"Manual": {"fields": ["OPENAI_DEMO"]}},
    "targets": {"github": {"demo/source": ["FIELD"]}},
    "rotation": {"FIELD": {"rotator": "demo"}}, "extra": {"keep": "it"},
}


# Only test code. The optional upstream checkout supplies exact scanner and
# merge functions. DevKey's runtime never imports or executes these files.
PIN = "5d4e8054c4bb3d16a0e588d61c81d75d4acb7e45"
HASHES = {
    "scanner/parsers/dotenv": "eb1179d21300055ff02dd6b40acbf393ab72d003d870e26ef605e07b4195a8c2",
    "scanner/parsers/workflow": "682001923db6a3b44ea966a9448418b774010b00bf5e363a3c85db5c4c0ab63f",
    "scanner/parsers/wrangler": "05dcf2ad7909bacb2fb63d63425cf1df407613a62a860702570782a09bcb93da",
    "scanner/index": "c14dde1aa8f9ba66f34bb3927d1953f87f2440c31d2248e55893638eefbc753b",
    "scanner/project": "d1e75d5a110561fd0047c9cc88145e2c3449a3545fc2e1dee6b06920260bca5f",
    "config": "af8572224b8b25c1c988046e37ce0940ac6f3ec59ef0734e725c856a49c23862",
}


def reference(checkout, directory):
    import hashlib
    import shutil
    node = Path(shutil.which("node")).resolve(strict=True)
    parts = {}
    for name, expected in HASHES.items():
        data = (checkout / "src" / (name + ".ts")).read_bytes()
        if hashlib.sha256(data).hexdigest() != expected:
            sys.exit(f"Expected unmodified ShipKey {PIN} scanner inputs.")
        parts[name] = data.decode()
    # Node 24 strips TS types. Expose the two internal helpers without a
    # project install. Pass a known repository instead of calling Git.
    entry = directory / "compare.mts"
    project, config = parts["scanner/project"], parts["config"]
    entry.write_text("\n".join([
        'import { readdir, readFile } from "node:fs/promises";',
        'import { join, relative, dirname } from "node:path";',
        *("\n".join(line for line in parts[name].splitlines() if not line.startswith("import "))
          for name in ("scanner/parsers/dotenv", "scanner/parsers/workflow",
                       "scanner/parsers/wrangler", "scanner/index")),
        project[project.index("function buildTargets("):project.index("async function detectProjectName(")],
        project[project.index("function collectDevVarsKeys("):],
        config[config.index("export function fieldProviders("):config.index("export interface ProjectContext")],
        config[config.index("export function mergeConfigs("):],
        """const root = process.cwd();
const targets = buildTargets(await scanWorkflows(root), await scanWrangler(root),
    "demo/source", await scan(root));
const existing = JSON.parse(await readFile("shipkey.json", "utf8"));
console.log(JSON.stringify(mergeConfigs(existing, {targets}).targets));""",
    ]))

    def upstream(root):
        result = subprocess.run([node, entry], cwd=root, env={}, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=10, check=True)
        return json.loads(result.stdout)
    return upstream


def targets(scan, root, active, draft, upstream):
    # Use the same workflow and Wrangler inputs as the permission checks.
    # Exercise both provider mappings without mixing environment variants.
    (root / ".dev.vars").write_text("DEMO_API=private-test-value\nWORKER_KEY=op://demo/app/key\n")
    (root / ".dev.vars.example").write_text("NOT_FOR_WORKER=\n")
    github = ["CLOUDFLARE_TOKEN", "OPENAI_DEMO", "STRIPE_SAMPLE"]
    worker = ["DEMO_API", "WORKER_KEY"]
    for mode in ("fresh", "append", "aliases"):
        prior, expected = {}, {}
        summary = {}
        for kind, dest, keys in (("github", "demo/source", github), ("cloudflare", "demo", worker)):
            if mode == "append":
                prior[kind] = {dest: ["FIELD", keys[0]]}
            if mode == "aliases":
                prior[kind] = {dest: {keys[0]: "FIELD"}}
            expected[kind] = {dest: ({"fresh": keys, "append": ["FIELD", *keys],
                                      "aliases": {keys[0]: "FIELD"}}[mode])}
            summary[kind] = {
                "detected": len(keys), "aliasMapPreserved": mode == "aliases",
                "added": {"fresh": len(keys), "append": len(keys)-1, "aliases": 0}[mode],
                "unmapped": len(keys)-1 if mode == "aliases" else 0,
            }
        prior.setdefault("github", {})["demo/unrelated"] = ["FIELD"]
        expected["github"]["demo/unrelated"] = ["FIELD"]
        config = dict(CURRENT, targets=prior, providers={"Manual": {"fields": ["FIELD", "OPENAI_DEMO"]}})
        active.write_text(json.dumps(config))
        original = active.read_bytes()
        draft.unlink()
        if upstream:
            assert upstream(root) == expected
        counts = scan("--draft", "demo", "--github", "demo/source", "--worker", "demo")
        assert counts == {"draftCreated": True, "activeConfigChanged": False, "targetReview": summary}
        assert active.read_bytes() == original and stat.S_IMODE(draft.stat().st_mode) == 0o600
        data = draft.read_bytes()
        assert b"private-test-value" not in data and b"op://" not in data
        assert json.loads(data)["targets"] == expected


def check(helper, root, extension, command, upstream):
    def scan(*args, success=True):
        result = subprocess.run(
            [helper, "scan", "--project", *args], cwd=root, env={},
            stdin=subprocess.DEVNULL, capture_output=True, timeout=10,
        )
        assert (result.returncode == 0) == success
        for fragment in (b"OPENAI_DEMO", b"op://", b"CLOUDFLARE_TOKEN", b"STRIPE_SAMPLE"):
            assert fragment not in result.stdout + result.stderr
        if success:
            assert not result.stderr
            return json.loads(result.stdout)
        assert not result.stdout

    (root / ".github/workflows").mkdir(parents=True)
    (root / ".github/workflows/demo.yml").write_text(WORKFLOW.replace("COMMAND", command))
    (root / "app").mkdir()
    (root / "app/.env").write_text("AWS_REGION=demo\nSUPABASE_TEST=\nOTHER=op://demo/project/name\n")
    (root / "app/package.json").write_text(json.dumps({
        "dependencies": {"@aws-sdk/client-" + package: "1" for package in AWS},
        "devDependencies": {"@supabase/supabase-js": "1", "stripe": "1"},
    }))
    bindings = [key for key in BINDINGS if key != "routes"]
    config = json.dumps(dict(name="demo", routes=["https://demo.invalid/*"],
                             **{key: {} for key in bindings}))
    if extension == "toml":
        config = 'name = "demo"\nroutes = ["https://demo.invalid/*"]\n' + "".join(
            "[" + key + "]\n" for key in bindings)
    elif extension == "jsonc":
        config = "// test\n" + config[:-1] + ", /*ok*/}"
    (root / ("wrangler." + extension)).write_text(config)
    active = root / "shipkey.json"
    active.write_text(json.dumps(CURRENT))
    original = active.read_bytes()
    draft = root / "shipkey.draft.json"
    report = scan()
    assert not draft.exists() and report["literalCount"] == 1
    assert report["workflowReferences"] == {"Cloudflare": 1, "OpenAI": 1, "Stripe": 1}
    assert [h["permission"] for h in report["hints"] if h["source"] == "workflow"] == [COMMANDS[command]]
    assert scan("--draft", "demo") == {"draftCreated": True, "activeConfigChanged": False}
    assert stat.S_IMODE(draft.stat().st_mode) == 0o600
    data = draft.read_bytes()
    scan("--draft", "demo", success=False)
    assert draft.read_bytes() == data and active.read_bytes() == original
    merged = json.loads(data)
    providers = merged.pop("providers")
    assert merged == {k: v for k, v in CURRENT.items() if k != "providers"}
    assert {k: p["fields"] for k, p in providers.items()} == {
        "Manual": ["OPENAI_DEMO"], "AWS": ["AWS_REGION"], "Cloudflare": ["CLOUDFLARE_TOKEN"],
        "General": ["OTHER"], "Stripe": ["STRIPE_SAMPLE"], "Supabase": ["SUPABASE_TEST"],
    }
    expected = {
        "AWS": set(AWS.values()), "Cloudflare": set(BINDINGS.values()) | {COMMANDS[command]},
        "Stripe": {"Secret key (full API access)"},
        "Supabase": {"anon key (client) / service_role key (admin)"},
    }
    assert {k: {h["permission"] for h in p["permissions"]}
            for k, p in providers.items() if "permissions" in p} == expected
    assert b"op://" not in data
    targets(scan, root, active, draft, upstream)
    return set.union(*expected.values())


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) not in (2, 3):
        sys.exit("Run python3 -I checks/shipkey-project.py /absolute/path/to/devkey [SHIPKEY_CHECKOUT]")
    helper = Path(sys.argv[1]).resolve(strict=True)
    permissions = set()
    with TemporaryDirectory() as harness:
        upstream = reference(Path(sys.argv[2]), Path(harness)) if len(sys.argv) == 3 else None
        for extension in ("toml", "json", "jsonc"):
            for command in COMMANDS:
                with TemporaryDirectory() as path:
                    permissions.update(check(helper, Path(path), extension, command, upstream))
    assert len(permissions) == 21
    print("Verified 24 synthetic ShipKey project baselines, 21 permission names and private draft preservation.")
    print("Verified 72 GitHub and Worker draft mappings against", PIN if upstream else "fixed fixtures")
