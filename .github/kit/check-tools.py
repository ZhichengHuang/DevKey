"""Run trusted local builds only. No network, credentials or profile files."""
import json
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


for name in ["openai", "anthropic", "xai", "deepseek", "openrouter", "gemini"]:
    host = "catalog.example.org"
    item = inspect("grant", data={
        "site": "https://accounts.example.org", "owner": "A"*43,
        "target": dict(gateway=host, environment="demo", provider=name, issuer=issuer),
    })
    version = "v1beta" if name == "gemini" else "v1"
    assert item["audience"] == f"https://{host}/{name}/{version}/models"
    assert item["method"] == "GET" and item["origin"] == "test" and item["maxSeconds"] == 60
    if name in ("gemini", "anthropic"):
        continue
    model = "org/example-text" if name == "openrouter" else "example-text"
    plan = inspect("grant", model, "32", command="inspect-text", data={
        "site": "https://accounts.example.org", "owner": "A"*43,
        "target": dict(gateway="private.example.org", environment="demo", provider=name, issuer=issuer),
    })
    assert plan["audience"] == f"https://private.example.org/{name}/v1/chat/completions"
    assert plan["mayBill"] and plan["promptStoredForReview"] and plan["method"] == "POST"
    assert plan["maxUses"] == 1 and plan["maxTokens"] == 32 and plan["model"] == model
    mode = "chat-stream" if name == "openai" else "chat-" + name
    chat = inspect("stream", "stream.example.org", "demo", mode, model, issuer)
    assert chat["audience"] == f"https://stream.example.org/{name}/v1/chat/completions"
    assert chat["method"] == "POST" and chat["mayBill"] and chat["maxTokens"] == 64
    assert chat["model"] == model and chat["issuer"] == issuer
print("Verified six catalog and four stream targets offline with both CLI binaries.")
