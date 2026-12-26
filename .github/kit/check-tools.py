"""Run trusted local builds only. No network, credentials or profile files."""
import base64
import json
import tempfile
from pathlib import Path
import subprocess
import sys

root = Path(sys.argv[1]).resolve()
issuer = "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo"  # RFC 8032 test vector


def inspect(tool, *args, data=None, command="inspect"):
    result = subprocess.run([root / ("devkey-" + tool), command, *args],
                            capture_output=True, timeout=10, check=True,
                            input=json.dumps(data).encode())
    assert not result.stderr
    return json.loads(result.stdout)


for name in ["openai", "anthropic", "xai", "deepseek", "openrouter", "gemini", "elevenlabs", "ark", "fish"]:
    host = "catalog.example.org"
    item = inspect("grant", data={
        "site": "https://accounts.example.org", "owner": "A"*43,
        "target": dict(gateway=host, environment="demo", provider=name, issuer=issuer),
    })
    path = {"gemini": "v1beta/models", "ark": "api/v3/models", "fish": "model"}.get(name, "v1/models")
    assert item["audience"] == f"https://{host}/{name}/{path}"
    assert item["method"] == "GET" and item["origin"] == "test" and item["maxSeconds"] == 60
    if name in ("gemini", "anthropic", "elevenlabs", "fish"):
        profile = dict(site="https://accounts.example.org", owner="A"*43,
                       target=dict(gateway=host, environment="demo", provider=name, issuer=issuer))
        denied = subprocess.run([root / "devkey-grant", "inspect-text", "sample", "32"],
                                input=json.dumps(profile).encode(), capture_output=True, timeout=10)
        assert denied.returncode != 0 and not denied.stdout
        continue
    model = "org/example-text" if name == "openrouter" else "example-text"
    profile = {
        "site": "https://accounts.example.org", "owner": "A"*43,
        "target": dict(gateway="private.example.org", environment="demo", provider=name, issuer=issuer),
    }
    plan = inspect("grant", model, "32", command="inspect-text", data=profile)
    for action in (["init"], ["pause"], ["resume", "a"*32], ["block", "B"*42+"A"], ["status"]):
        query = subprocess.run([root / "devkey-grant", "control-text", model, *action], capture_output=True,
                               timeout=10, check=True, input=json.dumps(profile).encode())
        assert not query.stderr and query.stdout.count(b";") == 1
        assert all(v.encode() in query.stdout for v in [issuer, model, plan["audience"]])
    path = "api/v3/chat/completions" if name == "ark" else "v1/chat/completions"
    assert plan["audience"] == f"https://private.example.org/{name}/{path}"
    assert plan["mayBill"] and plan["promptStoredForReview"] and plan["method"] == "POST"
    assert plan["maxUses"] == 1 and plan["maxTokens"] == 32 and plan["model"] == model
    mode = "chat-stream" if name == "openai" else "chat-" + name
    chat = inspect("stream", "stream.example.org", "demo", mode, model, issuer)
    assert chat["audience"] == f"https://stream.example.org/{name}/{path}"
    if name == "ark":
        assert chat["upstream"] == "https://ark.cn-beijing.volces.com/api/v3/chat/completions"
    assert chat["method"] == "POST" and chat["mayBill"] and chat["maxTokens"] == 64
    assert chat["model"] == model and chat["issuer"] == issuer
print("Verified nine catalog and five stream targets offline with both CLI binaries.")


for role in ("account", "gateway"):
    grant = root / "devkey-grant"
    query = subprocess.run([grant,"cleanup-query",role], capture_output=True, check=True, timeout=10)
    assert query.stdout.startswith(b"SELECT ") and query.stdout.strip().endswith(b";")
    assert query.stdout.count(b";") == 1 and not query.stderr
    report = dict(role=role, total=0, expired=0, overdue=0, malformed=0, enabled=0, indexed_ok=1)
    for overdue in [0,1]:
        report.update(total=overdue, expired=overdue, overdue=overdue)
        checked = subprocess.run([grant,"check-cleanup",role,"--restored"], capture_output=True,
                                 input=json.dumps([dict(success=True, results=[report])]).encode(), timeout=10)
        assert checked.returncode == overdue and bool(checked.stdout) == (overdue == 0)
print("Verified both offline cleanup queries and recovery checks.")

migration = subprocess.run([grant, "control-upgrade"], capture_output=True, check=True, timeout=10)
assert not migration.stderr
assert migration.stdout.startswith(b"SELECT ticket,expires FROM review_spent WHERE 0;")
assert b"CREATE TABLE review_control" in migration.stdout and b"DROP" not in migration.stdout
for enabled in (0, 1):
    status = dict(version="a"*32, enabled=enabled, since=enabled, resume_after=0, now=20,
                  indexed_ok=1, blocks=0, overdue=0)
    checked = subprocess.run([grant, "check-control", "--restored"], capture_output=True, timeout=10,
                             input=json.dumps([dict(success=True, results=[status])]).encode())
    assert checked.returncode == enabled and bool(checked.stdout) == (enabled == 0)
print("Verified four private gateway control plans, upgrade and recovery guard.")

# Public NIST P-256 generator, never used for a real review.
point = bytes.fromhex("046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296"
                      "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5")
with tempfile.TemporaryDirectory() as tmp:
    gate = Path(tmp).resolve() / "gate"
    reviewer = root / "devkey-review"
    pub = b"dk-review-1." + base64.urlsafe_b64encode(point).rstrip(b"=")
    init = subprocess.run([reviewer, "init-oidc", gate, "owner/project", "71",
                           "accounts.example.org", "stage", "receiver.example.org"],
                          input=pub, capture_output=True, check=True, timeout=10)
    assert not init.stderr and len(init.stdout.strip()) == 64
    assert json.loads((gate / "state.json").read_text())["version"] == 3
    assert subprocess.check_output([reviewer, "open", gate], timeout=10).strip() == b"[]"
    stage = gate.with_name("stage")
    args = [reviewer, "init-stage", stage, "owner/project", "71", "accounts.example.org",
            "test", "receiver.example.org", "ab"*16, "cd"*16,
            "c3c269e9-a564-400c-895e-30d23c758747", "9921"]
    bad = subprocess.run(args[:-1]+["0"], input=pub, capture_output=True, timeout=10)
    assert bad.returncode and not stage.exists()
    created = subprocess.run(args, input=pub, capture_output=True, check=True, timeout=10)
    assert not created.stderr and created.stdout == init.stdout
    config = json.loads((stage / "state.json").read_text())
    assert config["version"] == 4 and config["stage"]["script"] == "cd"*16
    assert subprocess.check_output([reviewer, "open", stage], timeout=10).strip() == b"[]"
    assert subprocess.check_output([reviewer, "stage-pending", stage], timeout=10).strip() == b"[]"
    review = "ca-" + "ab"*12
    for target, command in [(gate, ["stage-pending"]), (stage, ["stage-audit", review]),
                            (stage, ["stage-revoke", review, "cd"*16])]:
        refused = subprocess.run([reviewer, command[0], target, *command[1:]], timeout=10,
                                 input=b"", capture_output=True)
        assert refused.returncode and not refused.stdout
print("Verified the archived review binary checks pending cleanup and refuses untracked tokens.")
print("Verified the archived review binary creates an inactive Worker stage offline.")
print("Verified the archived review binary creates an inactive OIDC gate offline.")

# No real credentials, account or DNS. The synthetic path is never opened.
with tempfile.TemporaryDirectory() as tmp:
    plan = Path(tmp) / "plan"
    def site(action, host):
        return subprocess.run([
            root / "devkey-site", action, "example.org", plan,
            "--preview", "studio", "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2", "/Example/.cloudflared",
            "--subdomain", "mac-test",
            "--accounts", "test-worker", "test-d1", "b1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2", "19101",
            "--subdomain", host
        ], capture_output=True, timeout=10)
    assert site("prepare", "mac-test").returncode and not plan.exists()
    assert site("prepare", "accounts-test").returncode == 0
    assert site("check", "accounts-test").returncode == 0
    assert site("check", "wrong").returncode
    assert "hostname: mac-test.example.org" in (plan / "preview-studio/tunnel.yml").read_text()
    config = (plan / "accounts/wrangler.toml").read_text()
    assert 'AUDIENCE = "https://accounts-test.example.org"' in config and 'REGISTRATION = "closed"' in config
    # No Wrangler is on PATH. These refusals must happen before any process
    # or network request, including a read for the wrong site.
    admin = root / "devkey-accounts"
    args = ["example.org", plan,
            "--preview", "studio", "a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2", "/Example/.cloudflared",
            "--subdomain", "mac-test",
            "--accounts", "test-worker", "test-d1", "b1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2", "19101",
            "--subdomain", "accounts-test"]
    changed = subprocess.run([admin, "check-https", "--remote", *args[:-1], "wrong"],
                             input=b"", capture_output=True, env={"PATH": str(plan)}, timeout=10)
    assert changed.returncode and not changed.stdout and b"Configuration missing" in changed.stderr
    for action, data, message in [
            (["check-https", "--local"], b"", b"Usage"),
            (["check-site", "--local", "--roster-stdin"], b"devkey-roster-v1 https://wrong.example.org 0\n", b"Invalid roster"),
            (["review-approvals", "--local"], b"devkey-approvals-v1 https://wrong.example.org uuid 0\n", b"Invalid approvals list"),
            (["cancel", "--local", "--reviewed", "BAD"], b"", b"Usage"),
            (["cancel", "--remote", "--reviewed", "a"*64], b"", b"Remote changes require"),
            (["approve", "--local"], b"", b"Approval requires"),
            (["approve", "--remote"], b"", b"Remote changes require")]:
        result = subprocess.run([admin, *action, *args], input=data, capture_output=True,
                                env={"PATH": str(plan)}, timeout=10)
        assert result.returncode and not result.stdout and message in result.stderr
print("Verified the archived account tool refuses wrong rosters, closed registration and unattended remote approvals.")
print("Verified the archived site tool separates bridge and account subdomains offline.")
