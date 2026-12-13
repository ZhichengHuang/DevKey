#!/usr/bin/env bash
# Run from edge/ in a trusted source tree. Always use an empty target directory.
set -euo pipefail
export TZ=UTC LC_ALL=C CARGO_INCREMENTAL=0
: "${1:?pass a new absolute build directory outside the source tree}"
[[ "$1" = /* ]]
if [[ $(rustc --version) != 'rustc 1.100.1 (20ddd0171 2026-11-25)' || $(worker-build --version) != 0.9.0 ]]; then
  echo 'Expected Rust 1.100.1 and worker-build 0.9.0.' >&2
  exit 1
fi
# Refuse a nested destination before copying any source directories.
root=$(cd .. && pwd -P)
case "$(realpath -m "$1")/" in "$root"/*) exit 1 ;; esac
mkdir "$1"
work=$(cd "$1" && pwd -P)
for crate in edge gateway protocol cloud/routes; do
  mkdir -p "$work/$crate"
  cp "../$crate/Cargo.toml" "$work/$crate/"
  cp -R "../$crate/src" "$work/$crate/"
done
mkdir "$work/edge/pools"
cp pools/Cargo.toml "$work/edge/pools/"
cp -R pools/src "$work/edge/pools/"
cp Cargo.lock "$work/edge/"
cp Cargo.lock "$work/"
# Make all local path dependencies relative to the workspace root for Cargo's
# crate identity calculation. They must not introduce workspace dev dependencies.
printf '%s\n' '[workspace]' 'members=["edge"]' 'exclude=["gateway","protocol","edge/pools","cloud/routes"]' 'resolver="3"' >"$work/Cargo.toml"
cd "$work/edge"
export CARGO_TARGET_DIR="$work/target"
home=${CARGO_HOME:-$HOME/.cargo}
[[ "$home" = /* && "$home" != *[[:space:]]* && "$home" != *"="* ]]
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="--remap-path-prefix=$home=/cargo"
rustc --version
worker-build --version
cargo metadata --format-version 1 --locked >/dev/null
worker-build --release --no-opt
cmp Cargo.lock ../Cargo.lock
sha256sum build/{index.js,index_bg.wasm,package.json}
