#!/usr/bin/env bash
# Run from edge/ in a clean trusted Linux checkout. Does not deploy or log in.
set -euo pipefail
export TZ=UTC LC_ALL=C WRANGLER_SEND_METRICS=false WRANGLER_HIDE_BANNER=true
revision=$(git rev-parse HEAD)
[[ "$revision" =~ ^[0-9a-f]{40}$ ]]
git diff --quiet HEAD -- . ../gateway ../protocol ../LICENSE
test -z "$(git ls-files --others --exclude-standard -- . ../gateway ../protocol)"
work=$(mktemp -d)
stage="$work/stage"
out="${1:-$work/out}"
[[ "$out" = /* ]]
mkdir "$out"
mkdir -p "$stage/build" "$work/install"
cargo fmt --check
cargo test --locked
bash rebuild.sh "$work/isolated"
git diff --quiet HEAD -- Cargo.lock
cp "$work/isolated/edge/build/"{index.js,index_bg.wasm,package.json} "$stage/build/"
cp -R migrations "$stage/"
cp check.cjs check-phone.cjs check-realtime.cjs REALTIME.md wrangler.realtime.example.toml check-stream.cjs wrangler.stream.example.toml STREAM.md wrangler.example.toml wrangler.phone.example.toml README.md PHONE.md ../LICENSE "$stage/"
printf '%s\n' "$revision" > "$stage/REVISION"
(
  cd "$stage"
  grep -qx 'CATALOG_STATE = "disabled"' wrangler.example.toml
  grep -qx 'workers_dev = false' wrangler.example.toml
  grep -qx 'preview_urls = false' wrangler.example.toml
  grep -qx 'CATALOG_STATE = "disabled"' wrangler.phone.example.toml
  grep -qx 'workers_dev = false' wrangler.phone.example.toml
  grep -qx 'preview_urls = false' wrangler.phone.example.toml
  grep -qx 'CATALOG_STATE = "disabled"' wrangler.stream.example.toml
  grep -qx 'workers_dev = false' wrangler.stream.example.toml
  grep -qx 'preview_urls = false' wrangler.stream.example.toml
  grep -qx 'CATALOG_STATE = "disabled"' wrangler.realtime.example.toml
  grep -qx 'workers_dev = false' wrangler.realtime.example.toml
  grep -qx 'preview_urls = false' wrangler.realtime.example.toml
  files=(LICENSE README.md PHONE.md REVISION check.cjs check-phone.cjs check-realtime.cjs REALTIME.md wrangler.realtime.example.toml check-stream.cjs wrangler.stream.example.toml STREAM.md wrangler.example.toml wrangler.phone.example.toml migrations/0001_phone.sql build/*)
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
  wrangler deploy --dry-run --config wrangler.phone.example.toml --outdir "$work/dry-phone"
  wrangler deploy --dry-run --config wrangler.stream.example.toml --outdir "$work/dry-stream"
  wrangler deploy --dry-run --config wrangler.realtime.example.toml --outdir "$work/dry-realtime"
  node check-realtime.cjs | tee "$work/ws-cases"
  grep -Fxq 'Verified 48 isolated realtime WebSocket handshakes.' "$work/ws-cases"
  node check-stream.cjs | tee "$work/stream-cases"
  grep -Fxq 'Verified 42 isolated streaming requests with scoped sk1 and mid-stream revocation.' "$work/stream-cases"
  node check-phone.cjs | tee "$work/phone-cases"
  grep -Fxq 'Verified 58 isolated phone gateway requests with P-256 and D1.' "$work/phone-cases"
  node check.cjs | tee "$work/cases"
  grep -Fxq 'Verified 100 isolated Worker requests with synthetic signatures and revocations.' "$work/cases"
  sha256sum --check SHA256SUMS
)
(cd "$out"; sha256sum --check SHA256SUMS)
echo "Verified edge package for $revision in $out"
