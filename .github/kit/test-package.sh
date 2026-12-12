#!/usr/bin/env bash
# Run in a fresh runner after assembly, without the assembly step's GH_TOKEN.
# Only test source matching the checked-out commit. Never run a packaged app.
set -euo pipefail
export LC_ALL=C
: "${GITHUB_SHA:?}" "${RUNNER_TEMP:?}"
test "$GITHUB_SHA" = "$(git rev-parse HEAD)"
out="$RUNNER_TEMP/output"
work="$(mktemp -d "$RUNNER_TEMP/regression.XXXXXXXX")"
kit="$work/unpacked/DevKey"
archive=DevKey-preview-kit.zip

# Recompute the entire manifest. A partial manifest must not let an
# unlisted file through even when every listed digest is correct.
verify() {
  (cd "$out" && sha256sum "$archive" | cmp - SHA256SUMS)
  (
    cd "$kit"
    find . -type f ! -path './SHA256SUMS' -print0 | sort -z | xargs -0 sha256sum | cmp - SHA256SUMS
    test "$(head -n 1 BUILDS)" = "source $GITHUB_SHA"
    cmp START-HERE.md source/.github/kit/START-HERE.md
    diff -qr --no-dereference "$work/expected" source
  )
}

(cd "$out" && sha256sum "$archive" | cmp - SHA256SUMS)
mkdir "$work/expected"
git archive --format=tar "$GITHUB_SHA" | tar -xf - -C "$work/expected"
unzip -q "$out/$archive" -d "$work/unpacked"
verify
echo "Verified the unpacked source tree at $GITHUB_SHA"

# Keep builds outside the unzipped tree. An ordinary cargo test skips the
# optional Codex CLI test, which we require separately for the kit.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$work/target}"
unset DEVKEY_TEST_HELPER DEVKEY_PAIRED_HELPER DEVKEY_PAIRED_TEST
(
  cd "$kit/source"
  for crate in devkey devkey/desktop phone cloud gateway xtask; do
    args=()
    case "$crate" in devkey/desktop|phone) args=(--lib);; esac
    echo "Testing $crate"
    cargo test --locked --manifest-path "$crate/Cargo.toml" "${args[@]}"
  done
  codex --version
  cargo test --locked --manifest-path devkey/Cargo.toml --test codex -- --ignored --nocapture | tee "$work/codex.log"
  grep -Fxq 'test codex_discovers_and_calls_devkey ... ok' "$work/codex.log"
)
verify
echo 'Rechecked source, manifest and ZIP after regression tests.'
