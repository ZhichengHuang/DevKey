#!/usr/bin/env bash
# Run from a verified kit. The caller supplies a trusted devkey-review
# executable built independently of the original Worker ZIP.
set -euo pipefail
export LC_ALL=C
if [[ $# != 2 || "$1" != /* || "$2" != /* || ! -f "$2" || ! -x "$2" ]]; then
  echo 'Expected a new absolute build directory and an absolute path to devkey-review.' >&2
  exit 1
fi
case "$(realpath -m "$1")/" in "$(pwd -P)"/*) echo "Build outside the kit." >&2; exit 1 ;; esac
revision=$(awk '$1=="DevKey-accounts.zip"{print $2}' BUILDS)
digest=$(awk '$2=="./DevKey-accounts.zip"{print $1}' SHA256SUMS)
[[ "$revision" =~ ^[a-f0-9]{40}$ && "$digest" =~ ^[a-f0-9]{64}$ ]]
if [[ -n "${DEVKEY_EDGE_TOOLCHAIN:-}" ]]; then export RUSTUP_TOOLCHAIN="$DEVKEY_EDGE_TOOLCHAIN"; fi
bash source/cloud/rebuild.sh "$1" "$revision"
rebuilt="$1/out/DevKey-accounts.zip"
rebuilt_digest=$(sha256sum < "$rebuilt" | cut -d' ' -f1)
# Matching revision pins turn any content difference into a hard failure.
"$2" compare-accounts "$revision" "$digest" "$PWD/DevKey-accounts.zip" \
  "$revision" "$rebuilt_digest" "$rebuilt"
echo "Verified independent account Worker rebuild for $revision."
