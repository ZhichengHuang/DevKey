#!/usr/bin/env bash
# Run from edge/ in a clean trusted Linux checkout. Does not deploy or log in.
set -euo pipefail
export TZ=UTC LC_ALL=C WRANGLER_SEND_METRICS=false WRANGLER_HIDE_BANNER=true
revision=$(git rev-parse HEAD)
[[ "$revision" =~ ^[0-9a-f]{40}$ ]]
git diff --quiet HEAD -- . ../gateway ../LICENSE
test -z "$(git ls-files --others --exclude-standard -- . ../gateway)"
work=$(mktemp -d)
stage="$work/stage"
out="${1:-$work/out}"
[[ "$out" = /* ]]
mkdir "$out"
mkdir -p "$stage/build" "$work/install"
cargo fmt --check
cargo test --locked
worker-build --release --no-opt
git diff --quiet HEAD -- Cargo.lock
cp build/{index.js,index_bg.wasm,package.json} "$stage/build/"
cp check.cjs wrangler.example.toml README.md ../LICENSE "$stage/"
printf '%s\n' "$revision" > "$stage/REVISION"
(
  cd "$stage"
  grep -qx 'CATALOG_STATE = "disabled"' wrangler.example.toml
  grep -qx 'workers_dev = false' wrangler.example.toml
  grep -qx 'preview_urls = false' wrangler.example.toml
  files=(LICENSE README.md REVISION check.cjs wrangler.example.toml build/*)
  sha256sum "${files[@]}" > SHA256SUMS
  chmod 0644 SHA256SUMS "${files[@]}"
  touch -d "@$(git -C "$OLDPWD" show -s --format=%ct HEAD)" SHA256SUMS "${files[@]}"
  zip -q -X "$out/DevKey-edge.zip" SHA256SUMS "${files[@]}"
)
(cd "$out"; sha256sum DevKey-edge.zip | tee SHA256SUMS)
unzip -q "$out/DevKey-edge.zip" -d "$work/install"
(
  cd "$work/install"
  sha256sum --check SHA256SUMS
  wrangler deploy --dry-run --config wrangler.example.toml --outdir "$work/dry"
  node check.cjs | tee "$work/cases"
  grep -Fxq 'Verified 100 isolated Worker requests with synthetic signatures and revocations.' "$work/cases"
  sha256sum --check SHA256SUMS
)
(cd "$out"; sha256sum --check SHA256SUMS)
echo "Verified edge package for $revision in $out"
