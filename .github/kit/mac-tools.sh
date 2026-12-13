#!/usr/bin/env bash
# Only run on the trusted Apple Silicon build runner. No Developer ID required.
set -euo pipefail
test "$(uname -m)" = arm64
test "$(git rev-parse HEAD)" = "$GITHUB_SHA"
stage=$(mktemp -d "$RUNNER_TEMP/mac-tools.XXXXXXXX")
out="$RUNNER_TEMP/verified-tools"
mkdir "$out"
cp .github/kit/MAC-TOOLS.md "$stage/README.md"
cp deploy/grant/REVIEWED.md "$stage/"
cp deploy/grant/README.md "$stage/GRANT.md"
cp deploy/stream/README.md "$stage/STREAM.md"
cp LICENSE "$stage/"
printf '%s\n' "$GITHUB_SHA" > "$stage/REVISION"
for tool in devkey-grant devkey-stream; do
  install -m 0755 "$RUNNER_TEMP/cli/debug/$tool" "$stage/$tool"
  codesign --force --sign - --timestamp=none --identifier "dev.devkey.preview.$tool" "$stage/$tool"
done
(
  cd "$stage"
  files=(devkey-grant devkey-stream LICENSE REVISION README.md GRANT.md REVIEWED.md STREAM.md)
  shasum -a 256 "${files[@]}" > SHA256SUMS
  zip -q -X "$out/DevKey-Tools.zip" SHA256SUMS "${files[@]}"
)
(cd "$out" && shasum -a 256 DevKey-Tools.zip > SHA256SUMS)
check=$(mktemp -d "$RUNNER_TEMP/check-tools.XXXXXXXX")
unzip -q "$out/DevKey-Tools.zip" -d "$check"
(cd "$check" && shasum -a 256 -c SHA256SUMS)
for tool in devkey-grant devkey-stream; do
  test -x "$check/$tool"
  test "$(lipo -archs "$check/$tool")" = arm64
  codesign --verify --strict "$check/$tool"
  codesign -dvvv "$check/$tool" 2>"$RUNNER_TEMP/$tool.sign"
  grep -Fx 'Signature=adhoc' "$RUNNER_TEMP/$tool.sign"
  grep -Fx "Identifier=dev.devkey.preview.$tool" "$RUNNER_TEMP/$tool.sign"
done
python3 -I .github/kit/check-tools.py "$check"
(cd "$out" && shasum -a 256 -c SHA256SUMS)
