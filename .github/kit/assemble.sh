#!/usr/bin/env bash
# Build-only job. No downloaded application, script or installer is run here.
set -euo pipefail
export TZ=UTC LC_ALL=C
: "${GITHUB_REPOSITORY:?}" "${GITHUB_SHA:?}" "${RUNNER_TEMP:?}"
test "$(git rev-parse HEAD)" = "$GITHUB_SHA"
[[ "$GITHUB_SHA" =~ ^[a-f0-9]{40}$ ]]
work="$(mktemp -d "$RUNNER_TEMP/kit.XXXXXXXX")"
kit="$work/DevKey"
out="$RUNNER_TEMP/output"
mkdir "$kit" "$out"
git archive --format=tar --prefix=source/ "$GITHUB_SHA" | tar -xf - -C "$kit"
cp "$kit/source/.github/kit/START-HERE.md" "$kit/"
printf 'source %s\n' "$GITHUB_SHA" > "$kit/BUILDS"
api="repos/$GITHUB_REPOSITORY/actions"

# Accept only successful runs from this repository's main branch. Allow
# documentation-only changes since a build, never unbuilt code changes.
collect() {
  local workflow="$1" prefix="$2" member="$3" dest="$4"
  shift 4
  local run sha item id digest file wanted entry meta actual
  gh api "$api/workflows/$workflow.yml/runs?branch=main&status=success&per_page=20" \
    | jq -r --arg repo "$GITHUB_REPOSITORY" --arg path ".github/workflows/$workflow.yml" '
    .workflow_runs[] | select(.head_repository.full_name==$repo and .repository.full_name==$repo
      and .path==$path and .head_branch=="main" and .conclusion=="success"
      and (.event=="push" or .event=="workflow_dispatch")) | [.id,.head_sha] | @tsv' > "$work/runs"

  while read -r run sha; do
    [[ "$sha" =~ ^[a-f0-9]{40}$ && "$run" =~ ^[0-9]+$ ]] || exit 1
    git merge-base --is-ancestor "$sha" HEAD || continue
    git diff --quiet "$sha" HEAD -- ".github/workflows/$workflow.yml" "$@" || continue
    item="$(gh api "$api/runs/$run/artifacts" | jq -r --arg name "$prefix-$sha" '
      .artifacts[]|select(.name==$name and .expired==false)|[.id,.digest]|@tsv')"
    [[ -n "$item" ]] || continue
    read -r id digest <<< "$item"
    [[ "$id" =~ ^[0-9]+$ && "$digest" =~ ^sha256:[a-f0-9]{64}$ ]] || exit 1
    file="$work/$workflow.zip"
    gh api "$api/artifacts/$id/zip" > "$file"
    printf '%s  %s\n' "${digest#sha256:}" "$file" | sha256sum --check
    # Read only known entries as data, never extract paths supplied by ZIPs.
    entry="$(unzip -Z1 "$file" | awk -F/ -v name="$member" '$NF==name{print}')"
    [[ "$entry" =~ ^([a-zA-Z0-9-]+/)?[a-zA-Z0-9-]+\.zip$ ]] || exit 1
    meta="${entry%"$member"}SHA256SUMS"
    wanted="$(unzip -p "$file" "$meta" | awk -v name="$member" '$2==name{print $1}')"
    [[ "$wanted" =~ ^[a-f0-9]{64}$ ]] || exit 1
    unzip -p "$file" "$entry" > "$kit/$dest"
    actual="$(sha256sum "$kit/$dest" | cut -d' ' -f1)"
    test "$wanted" = "$actual"
    unzip -tqq "$kit/$dest"
    case "$workflow" in
      check)
        unzip -Z1 "$kit/$dest" > "$work/mac-files"
        grep -Fxq 'DevKey.app/Contents/Helpers/devkey' "$work/mac-files"
        grep -Fxq 'DevKey.app/Contents/Library/LaunchAgents/dev.devkey.preview.plist' "$work/mac-files"
        if grep -Fq 'LaunchDaemons' "$work/mac-files"; then exit 1; fi
        ;;
      phone)
        for screen in DevKey-Simulator.png DevKey-Pairing.png; do
          unzip -p "$file" "${entry%"$member"}$screen" > "$kit/$screen"
          test -s "$kit/$screen"
        done
        if cmp -s "$kit/DevKey-Simulator.png" "$kit/DevKey-Pairing.png"; then exit 1; fi
        ;;
      edge)
        python3 -I .github/kit/check-edge.py "$kit/$dest" "$kit/source" "$sha"
        ;;
      accounts)
        test "$(unzip -p "$kit/$dest" REVISION)" = "$sha"
        # Reject missing, extra, duplicate or modified migrations. The
        # operator must receive the instructions matching this schema.
        unzip -p "$kit/$dest" README.md | cmp - "$kit/source/cloud/PACKAGE.md"
        (
          cd "$kit/source/cloud"
          printf '%s\n' migrations/*.sql | sort > "$work/sql.expected"
          unzip -Z1 "$kit/$dest" | grep '^migrations/' | sort | cmp - "$work/sql.expected"
          for migration in migrations/*.sql; do
            unzip -p "$kit/$dest" "$migration" | cmp - "$migration"
          done
        )
        # Only the two source build directives may be absent from the prebuilt package.
        sed '/^\[build\]$/d; /^command = "worker-build /d' "$kit/source/cloud/wrangler.example.toml" > "$work/expected.toml"
        unzip -p "$kit/$dest" wrangler.example.toml > "$work/packaged.toml"
        cmp "$work/expected.toml" "$work/packaged.toml"
        grep -Fx 'REGISTRATION = "closed"' "$work/packaged.toml"
        grep -Fx 'name = "AUTH_LIMIT"' "$work/packaged.toml"
        grep -Fx 'simple = { limit = 30, period = 60 }' "$work/packaged.toml"
        ;;
    esac
    printf '%s %s https://github.com/%s/actions/runs/%s %s\n' "$dest" "$sha" "$GITHUB_REPOSITORY" "$run" "$digest" >> "$kit/BUILDS"
    return 0
  done < "$work/runs"
  echo "::error::No matching verified artifact. Run $workflow.yml on main, then repeat this job."
  exit 1
}
collect check DevKey-macOS-arm64-preview DevKey.zip DevKey-Mac.zip devkey protocol gateway xtask LICENSE
collect phone DevKey-iOS-simulator DevKey-Simulator.zip DevKey-Simulator.zip phone protocol xtask LICENSE cloud/routes cloud/src cloud/Cargo.toml cloud/Cargo.lock
collect edge DevKey-edge DevKey-edge.zip DevKey-edge.zip edge protocol gateway cloud/routes LICENSE
collect accounts DevKey-accounts DevKey-accounts.zip DevKey-accounts.zip cloud LICENSE

cat "$kit/BUILDS"
(
  cd "$kit"
  find . -type f ! -path './SHA256SUMS' -print0 | LC_ALL=C sort -z | xargs -0 sha256sum > SHA256SUMS
)
# Preserve all four prebuilt payloads byte-for-byte. Normalize only the
# outer wrapper so two independent assemblers can compare its digest.
epoch="$(git show -s --format=%ct "$GITHUB_SHA")"
(
  cd "$work"
  find DevKey -type f -exec chmod 0644 {} + -exec touch -d "@$epoch" {} +
  find DevKey -type f | sort | zip -q -0 -X "$out/DevKey-preview-kit.zip" -@
)
mkdir "$work/verify"
unzip -q "$out/DevKey-preview-kit.zip" -d "$work/verify"
(cd "$work/verify/DevKey" && sha256sum --check --quiet SHA256SUMS)
(cd "$out" && sha256sum DevKey-preview-kit.zip | tee SHA256SUMS)
