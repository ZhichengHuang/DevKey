#!/usr/bin/env bash
# DevKey. Run in a trusted Linux setup environment before adding credentials.
(
set -euo pipefail
umask 077
revision='@COMMIT@'
resource='@RESOURCE@'
source_url='https://github.com/ZhichengHuang/DevKey.git'
cargo_flags=(--locked)
if [[ $# == 2 && $1 == --offline && $2 == /* ]]; then
  source_url=$2
  cargo_flags+=(--offline)
  export GIT_ALLOW_PROTOCOL=file
elif [[ $# == 0 ]]; then
  export GIT_ALLOW_PROTOCOL=https
else
  echo "Expected no arguments or --offline /trusted/DevKey" >&2
  exit 2
fi
[[ $(uname -s) == Linux && $HOME == /* && $HOME != / ]]
base="$HOME/.devkey-cloud"
if [[ ! -d "$base" ]]; then mkdir -m 700 -- "$base"; fi
[[ ! -L "$base" && -O "$base" && $(stat -c %a -- "$base") == 700 ]]
slot="$base/$revision-$resource"
# Refuse overlapping or interrupted installations for the same slot.
work="$base/.build-$revision-$resource"
mkdir -m 700 -- "$work" || { echo "Build in progress or interrupted. Check the staging directory." >&2; exit 1; }
trap 'rm -rf -- "$work"' EXIT
cd "$work"
# Keep the private staging directory out of panic locations and binary comparisons.
cargo_home=$(realpath -m -- "${CARGO_HOME:-$HOME/.cargo}")
[[ $work != *$'\x1f'* && $cargo_home != *$'\x1f'* && $cargo_home != / ]]
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$work=/devkey-build"$'\x1f'"--remap-path-prefix=$cargo_home=/cargo"
export CARGO_PROFILE_RELEASE_STRIP=symbols
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES
export GIT_TERMINAL_PROMPT=0 GIT_NO_REPLACE_OBJECTS=1
git init -q --bare repo
git -C repo -c credential.helper= -c http.followRedirects=false fetch -q --no-tags --depth=1 -- "$source_url" "$revision"
[[ $(git -C repo rev-parse 'FETCH_HEAD^{commit}') == "$revision" ]]
git -C repo archive "$revision" cloud protocol/src/details.rs deploy/grant edge/review-spent.sql | tar -xf -
# Keep every local path dependency under the same workspace root. Otherwise
# Cargo uses absolute paths for dependencies outside deploy/grant and rustc
# path remapping alone cannot make the release independent of HOME.
printf '%s\n' '[workspace]' 'resolver = "3"' 'members = ["deploy/grant"]' 'exclude = ["cloud"]' > Cargo.toml
cp deploy/grant/Cargo.lock Cargo.lock
mkdir result
cat > result/route.json <<'DEVKEY_ROUTE'
@ROUTE@
DEVKEY_ROUTE
if [[ -e "$slot" || -L "$slot" ]]; then
  [[ -d "$slot" && ! -L "$slot" && -O "$slot" && $(stat -c %a -- "$slot") == 700 ]]
  [[ -f "$slot/route.json" && ! -L "$slot/route.json" ]]
  cmp -s -- result/route.json "$slot/route.json" || { echo "Conflicting route." >&2; exit 1; }
fi
cargo build "${cargo_flags[@]}" --release --manifest-path deploy/grant/Cargo.toml --target-dir "$work/target"
install -m 700 target/release/devkey-grant result/devkey-grant
[[ $(result/devkey-grant cloud-route < result/route.json) == "$resource" ]]
if [[ -e "$slot" || -L "$slot" ]]; then
  [[ -d "$slot" && ! -L "$slot" && -O "$slot" && $(stat -c %a -- "$slot") == 700 ]]
  for name in devkey-grant route.json; do
    file="$slot/$name"
    [[ -f "$file" && ! -L "$file" && -O "$file" ]]
    [[ $(stat -c %a -- "$file") == $(stat -c %a "result/$name") ]]
    cmp -s -- "result/$name" "$file" || { echo "Conflicting installation. Keep it separate for review." >&2; exit 1; }
  done
else
  mv -Tn -- result "$slot"
  [[ ! -e result ]]
fi
printf 'DevKey %s verified. No device enrolled.\n' "$resource"
)
