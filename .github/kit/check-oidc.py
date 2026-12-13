"""Exercise the exact workflow shell against two inert, synthetic endpoints."""
import os
from pathlib import Path
import subprocess
from textwrap import dedent

template = Path("deploy/review/devkey-export.yml.example").read_text()
assert template.count("run: |") == 1 and template.count("id-token: write") == 1
assert "actions/checkout" not in template and "${{ secrets." not in template
assert "environment: devkey-export" in template and "workflow_dispatch:" in template
script = dedent(template.split("run: |\n", 1)[1])
# A shell function shadows curl. No external endpoint can be selected by
# the fixture. Assert exact delivery on stdin, including the two audiences.
mock = r"""
curl() {
  local header
  read -r header || return 80
  [[ "$*" != *synthetic* && "$*" != *aaa.bbb* && "$*" != *--location* ]] || return 81
  [[ "$*" == *"--header @-"* && "$*" == *"--proto =https"* ]] || return 82
  if [[ "${!#}" == "https://issuer.invalid/token?api=1&audience=urn%3Adevkey%3Aaccounts-export%3Av1%3A$CHALLENGE" ]]; then
    [[ "$header" == 'Authorization: Bearer synthetic' ]] || return 83
    printf '%s' "$REPLY_JSON"
  elif [[ "${!#}" == "https://receiver.example.org/v1/devkey/export" ]]; then
    [[ "$header" == 'Authorization: Bearer aaa.bbb.ccc' && -z "${ACTIONS_ID_TOKEN_REQUEST_TOKEN:-}" ]] || return 84
    printf '%s' "$STATUS"
  else
    return 85
  fi
}
"""
env = dict(PATH=os.environ["PATH"], ACTIONS_ID_TOKEN_REQUEST_TOKEN="synthetic",
           ACTIONS_ID_TOKEN_REQUEST_URL="https://issuer.invalid/token?api=1",
           CHALLENGE="f"*64, RECEIVER="receiver.example.org", STATUS="204",
           REPLY_JSON='{"value":"aaa.bbb.ccc"}')
for bad in [{}, dict(STATUS="302"), dict(REPLY_JSON='{"value":"broken"}'),
            dict(RECEIVER="user@receiver.example.org"), dict(CHALLENGE="0"*63),
            dict(ACTIONS_ID_TOKEN_REQUEST_URL="http://issuer.invalid/token?api=1")]:
    result = subprocess.run(["bash", "-c", mock+script], timeout=10,
                            env={**env, **bad}, capture_output=True)
    assert (result.returncode != 0) == bool(bad)
    assert not result.stdout and not result.stderr
print("Verified the manual OIDC sender with simulated endpoints and no credential output.")
