#!/usr/bin/env bash
# Inspect pre-signed public snapshots with the exact CLI being packaged.
set -euo pipefail
samples=deploy/review/tests/rules
tool="${1:?devkey-review path required}"
"$tool" shipkey-rules "$samples/signer.pub" "$samples/routes.txt" | jq -e '
  .format == "devkey.shipkey.rules.v1" and .current.accountWideWrites == [] and
  .changes == null and .livePolicyChecked == false and .deploymentAuthorized == false'
status=0
review=$("$tool" shipkey-rules "$samples/signer.pub" "$samples/routes.txt" "$samples/account.txt") || status=$?
test "$status" = 2
jq -e '
  .changes.changed == ["p-sample","p-sample-stage"] and
  .changes.changed == .current.accountWideWrites and
  .changes.accountWritesAdded["p-sample"] == ["D1 Write","Containers Write","Cloudchamber Write"] and
  .previous.accountWideWrites == [] and
  .current.rules["p-sample"].cloudflare[3] ==
     {"scope":"account","permissions":["Containers Write","Cloudchamber Write"]} and
  .livePolicyChecked == false and .deploymentAuthorized == false' <<< "$review"
status=0
review=$("$tool" shipkey-rules "$samples/signer.pub" "$samples/account.txt" "$samples/routes.txt" 2>/dev/null) || status=$?
test "$status" = 1 && test -z "$review" || exit 1
echo 'Checked upstream deploy signatures, account-wide container access and rollback refusal.'
