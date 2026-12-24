#!/usr/bin/env bash
# Fresh Apple Silicon CI checkout only. Intentionally unusable test inputs:
# no signing identity, provisioning profile or connected device is required.
set -euo pipefail
[[ $(uname -m) == arm64 && $(uname -s) == Darwin && $# == 1 ]]
case "$1" in
  mac|iphone) ;;
  *) exit 2 ;;
esac
work=$(mktemp -d "${RUNNER_TEMP:?}/prebuild.XXXXXXXX")
export TMPDIR="$work/"
export DEVKEY_SIGNING_KEYCHAIN="$work/PRIVATE_TEST_missing.keychain-db"
export DEVKEY_IOS_PROFILE="$work/PRIVATE_TEST_missing.mobileprovision"
export DEVKEY_IOS_IDENTITY=PRIVATE_TEST_missing
export DEVKEY_MAC_IDENTITY=PRIVATE_TEST_missing
export DEVKEY_APPLE_TEAM_ID=INVALID
export DEVKEY_IOS_UDID=PRIVATE_TEST_missing
export DEVKEY_IOS_ID=org.example.devkey
test ! -e dist
cargo run --locked --manifest-path xtask/Cargo.toml -- prebuild "$1" </dev/null | tee "$work/result"
grep -Fxq "prebuild $1 passed (temporary app removed, no developer signing or installation)" "$work/result"
if grep -Fq PRIVATE_TEST "$work/result"; then exit 1; fi
test ! -e dist
test -z "$(find "$work" -name 'devkey-prebuild-*' -print -quit)"
if [[ "$1" == mac ]]; then
  for bin in devkey devkey-desktop; do
    /usr/bin/lipo "target/apple/aarch64-apple-darwin/release/$bin" -verify_arch arm64
  done
fi
echo "Verified $1 prebuild on Apple Silicon with unavailable signing settings."
