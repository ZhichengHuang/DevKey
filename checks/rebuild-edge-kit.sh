#!/usr/bin/env bash
# Invoke from a verified, unpacked DevKey kit root on trusted Linux x86_64.
# Never use the embedded Worker as a build tool or run its JavaScript.
set -euo pipefail
export LC_ALL=C
: "${1:?pass a new absolute build directory outside the kit}"
[[ "$#" == 1 && "$1" = /* ]]
kit=$(pwd -P)
case "$(realpath -m "$1")/" in "$kit"/*) echo "Build outside the kit." >&2; exit 1 ;; esac
test ! -e "$1" && test ! -L "$1" || { echo "Use a new build directory." >&2; exit 1; }
revision=$(awk '$1=="DevKey-edge.zip"{print $2}' BUILDS)
[[ "$revision" =~ ^[a-f0-9]{40}$ ]]
(
  cd source
  python3 -I .github/kit/check-edge.py "$kit/DevKey-edge.zip" . "$revision"
  (
    cd edge
    if [[ -n "${DEVKEY_EDGE_TOOLCHAIN:-}" ]]; then export RUSTUP_TOOLCHAIN="$DEVKEY_EDGE_TOOLCHAIN"; fi
    bash rebuild.sh "$1"
  )
  python3 -I .github/kit/check-edge.py "$kit/DevKey-edge.zip" . "$revision" "$1/edge"
)
echo "Verified independent Worker rebuild for $revision."
