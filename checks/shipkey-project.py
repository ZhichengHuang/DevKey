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


def check(helper, root, extension, command):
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
    return set.union(*expected.values())


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 2:
        sys.exit("Run python3 -I checks/shipkey-project.py /absolute/path/to/devkey")
    helper = Path(sys.argv[1]).resolve(strict=True)
    permissions = set()
    for extension in ("toml", "json", "jsonc"):
        for command in COMMANDS:
            with TemporaryDirectory() as path:
                permissions.update(check(helper, Path(path), extension, command))
    assert len(permissions) == 21
    print("Verified 24 synthetic ShipKey project baselines, 21 permission names and private draft preservation.")
