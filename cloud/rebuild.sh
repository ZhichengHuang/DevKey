#!/usr/bin/env bash
# Rebuild only from trusted source. Supply the verified source revision.
# Kit verification compares contents and does not need the original ZIP time.
set -euo pipefail
export TZ=UTC LC_ALL=C CARGO_INCREMENTAL=0
if [[ $# -lt 2 || $# -gt 3 || "$1" != /* || ! "$2" =~ ^[a-f0-9]{40}$ ]]; then
  echo "Use bash rebuild.sh NEW_ABSOLUTE_DIRECTORY REVISION [COMMIT_EPOCH]" >&2
  exit 1
fi
revision="$2"
epoch="${3:-315532800}"
[[ "$epoch" =~ ^[0-9]{9,10}$ ]]
if [[ $(rustc --version) != 'rustc 1.100.1 (20ddd0171 2026-11-25)' || $(worker-build --version) != 0.9.0 ]]; then
  echo 'Expected Rust 1.100.1 and worker-build 0.9.0.' >&2
  exit 1
fi
source_dir=$(cd "$(dirname "$0")" && pwd -P)
case "$(realpath -m "$1")/" in "$source_dir"/*) echo "Build outside the source directory." >&2; exit 1 ;; esac
home=${CARGO_HOME:-$HOME/.cargo}
[[ "$home" = /* && "$home" != *[[:space:]]* && "$home" != *"="* ]]
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="--remap-path-prefix=$home=/cargo"
mkdir -m 700 "$1"
cd "$1"
work=$(pwd -P)
mkdir -p cloud/routes protocol/src
cp "$source_dir"/../protocol/src/details.rs protocol/src/
cp "$source_dir"/{Cargo.toml,Cargo.lock} cloud/
cp -R "$source_dir"/{src,migrations} cloud/
mkdir cloud/history
cp "$source_dir"/history/{schema.rs,catalog.sql,paid.sql} cloud/history/
cp -R "$source_dir"/routes/{Cargo.toml,src} cloud/routes/
# Make the local route crate's identity independent of the checkout path.
printf '%s\n' '[workspace]' 'members=["cloud"]' 'exclude=["cloud/routes"]' 'resolver="3"' >Cargo.toml
cp cloud/Cargo.lock .
export CARGO_TARGET_DIR="$work/target"
cd cloud
cargo metadata --format-version 1 --locked >/dev/null
worker-build --release --no-opt
cmp Cargo.lock ../Cargo.lock
sha256sum build/{index.js,index_bg.wasm,package.json}

stage="$work/stage"
out="$work/out"
mkdir -p "$stage/build" "$stage/migrations" "$out"
cp build/{index.js,index_bg.wasm,package.json} "$stage/build/"
cp migrations/*.sql "$stage/migrations/"
cp "$source_dir/../LICENSE" "$stage/"
cp "$source_dir/PACKAGE.md" "$stage/README.md"
printf '%s\n' "$revision" > "$stage/REVISION"
sed '/^\[build\]$/d; /^command = "worker-build /d' "$source_dir/wrangler.example.toml" > "$stage/wrangler.example.toml"
(
  cd "$stage"
  grep -qx 'REGISTRATION = "closed"' wrangler.example.toml
  grep -qx 'name = "AUTH_LIMIT"' wrangler.example.toml
  grep -Fqx 'simple = { limit = 30, period = 60 }' wrangler.example.toml
  grep -qx 'workers_dev = false' wrangler.example.toml
  grep -qx 'preview_urls = false' wrangler.example.toml
  if grep -qE 'worker-build|^\[build\]' wrangler.example.toml; then exit 1; fi
  files=(LICENSE REVISION README.md wrangler.example.toml build/* migrations/*.sql)
  sha256sum "${files[@]}" > SHA256SUMS
  chmod 0644 SHA256SUMS "${files[@]}"
  touch -d "@$epoch" SHA256SUMS "${files[@]}"
  zip -q -X "$out/DevKey-accounts.zip" SHA256SUMS "${files[@]}"
)
(cd "$out" && sha256sum DevKey-accounts.zip > SHA256SUMS)
