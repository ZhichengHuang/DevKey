#!/usr/bin/env bash
# Run from edge/ in a clean trusted Linux checkout. Does not deploy or log in.
set -euo pipefail
export TZ=UTC LC_ALL=C WRANGLER_SEND_METRICS=false WRANGLER_HIDE_BANNER=true
revision=$(git rev-parse HEAD)
[[ "$revision" =~ ^[0-9a-f]{40}$ ]]
git diff --quiet HEAD -- . ../gateway ../protocol ../cloud/routes ../LICENSE
test -z "$(git ls-files --others --exclude-standard -- . ../gateway ../protocol ../cloud/routes)"
work=$(mktemp -d)
stage="$work/stage"
out="${1:-$work/out}"
[[ "$out" = /* ]]
mkdir "$out"
mkdir -p "$stage/build" "$work/install"
cargo fmt --all --check
cargo test --locked
bash rebuild.sh "$work/isolated"
git diff --quiet HEAD -- Cargo.lock
cp "$work/isolated/edge/build/"{index.js,index_bg.wasm,package.json} "$stage/build/"
cp -R pool-migrations migrations "$stage/"
cp check.cjs check-window.cjs check-phone.cjs check-cooldown.cjs check-live.cjs LIVE.md review-spent.sql account-ticket.sql wrangler.status.example.toml wrangler.live.example.toml wrangler.live-registry.example.toml check-registry.cjs REGISTRY.md wrangler.registry.example.toml check-pool.cjs POOL.md wrangler.pool.example.toml check-asc.cjs check-asc-phone.cjs wrangler.asc-phone.example.toml ASC.md wrangler.asc.example.toml check-realtime.cjs REALTIME.md wrangler.realtime.example.toml check-stream.cjs wrangler.stream.example.toml STREAM.md wrangler.example.toml wrangler.phone.example.toml README.md PHONE.md ../LICENSE "$stage/"
printf '%s\n' "$revision" > "$stage/REVISION"
(
  cd "$stage"
  for config in wrangler{,.asc,.asc-phone,.phone,.stream,.realtime,.pool,.registry,.live,.live-registry,.status}.example.toml; do
    grep -qx 'CATALOG_STATE = "disabled"' "$config"
    grep -qx 'workers_dev = false' "$config"
    grep -qx 'preview_urls = false' "$config"
  done
  grep -qx 'POOL_ALLOW_PAID = "false"' wrangler.pool.example.toml
  for config in wrangler.{pool,registry}.example.toml; do
    grep -qx 'POOL_COOLDOWN = "off"' "$config"
  done
  files=(LICENSE README.md PHONE.md REVISION check.cjs check-window.cjs check-phone.cjs check-cooldown.cjs check-live.cjs LIVE.md review-spent.sql account-ticket.sql wrangler.status.example.toml wrangler.live.example.toml wrangler.live-registry.example.toml check-registry.cjs REGISTRY.md wrangler.registry.example.toml check-pool.cjs POOL.md wrangler.pool.example.toml check-asc.cjs check-asc-phone.cjs wrangler.asc-phone.example.toml ASC.md wrangler.asc.example.toml check-realtime.cjs REALTIME.md wrangler.realtime.example.toml check-stream.cjs wrangler.stream.example.toml STREAM.md wrangler.example.toml wrangler.phone.example.toml migrations/0001_phone.sql pool-migrations/0001_pool.sql build/*)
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
  wrangler deploy --dry-run --config wrangler.asc-phone.example.toml --outdir "$work/dry-asc-phone"
  wrangler deploy --dry-run --config wrangler.asc.example.toml --outdir "$work/dry-asc"
  wrangler deploy --dry-run --config wrangler.realtime.example.toml --outdir "$work/dry-realtime"
  wrangler deploy --dry-run --config wrangler.pool.example.toml --outdir "$work/dry-pool"
  wrangler deploy --dry-run --config wrangler.registry.example.toml --outdir "$work/dry-registry"
  for mode in status live live-registry; do
    wrangler deploy --dry-run --config "wrangler.$mode.example.toml" --outdir "$work/dry-$mode"
  done
  node check-live.cjs | tee "$work/live-cases"
  grep -Fxq 'Verified 156 live account pool requests, 216 private checks and 44 single forwards.' "$work/live-cases"
  node check-live.cjs --providers | tee "$work/provider-cases"
  grep -Fxq 'Verified 630 live account pool requests, 812 private checks and 182 single forwards.' "$work/provider-cases"
  wrangler d1 migrations apply POOL_DB --local --config wrangler.registry.example.toml
  node check-cooldown.cjs | tee "$work/cooldown-cases"
  grep -Fxq 'Verified 66 isolated cooldown requests and 56 single forwards.' "$work/cooldown-cases"
  node check-registry.cjs | tee "$work/registry-cases"
  grep -Fxq 'Verified 52 isolated registry requests and 24 single forwards.' "$work/registry-cases"
  node check-pool.cjs | tee "$work/pool-cases"
  grep -Fxq 'Verified 140 isolated pool requests and 84 single forwards.' "$work/pool-cases"
  node check-window.cjs
  node check-asc-phone.cjs | tee "$work/asc-phone-cases"
  grep -Fxq 'Verified 60 isolated App Store Connect phone requests with P-256 and D1.' "$work/asc-phone-cases"
  node check-asc.cjs | tee "$work/asc-cases"
  grep -Fxq 'Verified 56 isolated App Store Connect requests and 18 scoped Apple JWTs.' "$work/asc-cases"
  node check-realtime.cjs | tee "$work/ws-cases"
  grep -Fxq 'Verified 48 isolated realtime WebSocket handshakes.' "$work/ws-cases"
  node check-stream.cjs | tee "$work/stream-cases"
  grep -Fxq 'Verified 42 isolated streaming requests with scoped sk1 and mid-stream revocation.' "$work/stream-cases"
  node check-stream.cjs --providers | tee "$work/extra-stream-cases"
  grep -Fxq 'Verified 210 isolated streaming requests with scoped sk1 and mid-stream revocation.' "$work/extra-stream-cases"
  node check-phone.cjs | tee "$work/phone-cases"
  grep -Fxq 'Verified 58 isolated phone gateway requests with P-256 and D1.' "$work/phone-cases"
  node check.cjs --federated | tee "$work/federated-cases"
  grep -Fxq 'Verified 110 federated catalog binding requests with synthetic signatures and revocations.' "$work/federated-cases"
  node check.cjs | tee "$work/cases"
  grep -Fxq 'Verified 100 isolated Worker requests with synthetic signatures and revocations.' "$work/cases"
  sha256sum --check SHA256SUMS
)
(cd "$out"; sha256sum --check SHA256SUMS)
echo "Verified edge package for $revision in $out"
