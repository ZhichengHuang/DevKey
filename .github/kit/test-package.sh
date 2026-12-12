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
  for crate in devkey devkey/desktop phone cloud gateway xtask deploy; do
    args=()
    case "$crate" in devkey/desktop|phone) args=(--lib);; esac
    echo "Testing $crate"
    cargo test --locked --manifest-path "$crate/Cargo.toml" "${args[@]}" | tee -a "$work/tests.log"
  done
  # Require the scoped readback and phone UI checks to run, even if a
  # future test filter, ignore marker or rename changes test discovery.
  for check in network_evidence_is_domain_separated_bounded_and_read_only \
      network_readback_tracks_wake_expiry_disconnect_and_missing_restore_log \
      recovery_retry_updates_only_its_own_decisions_even_after_disconnect \
      sites::tests::network_receipt_requires_matching_mode_attempt_and_decision \
      tests::reader::encrypted_screen_confirms_simulated_recovery_after_lost_reply_and_disconnect \
      tests::phone_approves_limited_vpn_rounds_and_revokes_between_them; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  echo 'Verified request-specific network recovery and encrypted phone readback.'
  # Only synthetic project data. Check both exit status and the complete
  # redacted output before accepting the inventory feature in the kit.
  (
    set -eu
    umask 077
    mkdir "$work/inventory"
    cd "$work/inventory"
    printf '%s\n' 'OPENAI_CANARY=' 'OTHER_CANARY=' > .env.example
    printf '%s\n' 'OPENAI_CANARY=op://example/item/field' 'LOCAL_CANARY=value-canary' > .env.local
    if "$CARGO_TARGET_DIR/debug/devkey" scan --check --compare .env.example .env.local >result 2>errors; then
      exit 1
    fi
    ! grep -Eq 'CANARY|canary|op://|\.env' result errors || exit 1
    jq -e '.checkPassed == false and .literalCount == 1 and
      .difference == {"missingTemplateLines":[2],"extraLocalLines":[2]} and
      .files[1].rows == [{"kind":"referenceLike","provider":"OpenAI","line":1},
      {"kind":"literal","provider":"General","line":2}]' result >/dev/null
    printf '%s\n' 'OTHER_CANARY=' 'OPENAI_CANARY=op://example/item/field' > .env.local
    "$CARGO_TARGET_DIR/debug/devkey" scan --check --compare .env.example .env.local | jq -e '.checkPassed' >/dev/null
    echo 'Verified redacted local inventory and template comparison on synthetic files.'
  )
  # Model key maintenance must reject automation before creating any state.
  (
    export DEVKEY_HOME="$work/no-model-keys"
    for action in add replace remove; do
      if "$CARGO_TARGET_DIR/debug/devkey" model-key "$action" demo openai </dev/null >"$work/out" 2>"$work/err"; then
        exit 1
      fi
      test ! -s "$work/out"
      grep -q 'requires a local macOS terminal' "$work/err"
      test ! -e "$DEVKEY_HOME"
    done
    echo 'Verified noninteractive model-key commands leave no state.'
  )
  # Test the documented client on an isolated empty home. No Mac service,
  # Keychain, real approval or provider is available to this process.
  (
    set +x
    export DEVKEY_HOME
    DEVKEY_HOME=$(mktemp -d /tmp/devkey-http.XXXXXXXX)
    trap 'rmdir "$DEVKEY_HOME"' EXIT
    IFS= read -r descriptor < <("$CARGO_TARGET_DIR/debug/devkey" models-http openai 'Offline test')
    socket=$(printf '%s\n' "$descriptor" | jq -er '.socket')
    [[ "$socket" == "$DEVKEY_HOME"/models-*.sock && -S "$socket" ]]
    result=$(printf '%s\n' "$descriptor" | jq -er '"X-DevKey-Ticket: " + .ticket' |
      curl -q --silent --show-error --max-time 10 --noproxy '*' \
        --unix-socket "$socket" --http1.1 --header @- --write-out ' %{http_code}' http://localhost/v1/models)
    test "$result" = '{"error":"catalog_unavailable"} 502'
    test ! -e "$socket"
    echo 'Verified single-use curl request fails closed without the Mac service.'
  )

  # Check that custom-domain settings change only routing and audience.
  cargo run --locked --offline --manifest-path deploy/Cargo.toml -- example.org "$work/site"
  sed -e '/^preview_urls = false$/a routes = [{ pattern = "devkey-accounts.example.org", custom_domain = true }]' \
      -e 's/https:\/\/devkey.example.com/https:\/\/devkey-accounts.example.org/' \
      < <(unzip -p "$kit/DevKey-accounts.zip" wrangler.example.toml) \
      | cmp - "$work/site/accounts/wrangler.site.toml"
  echo 'Verified independent site templates against the archived Worker.'
  codex --version
  cargo test --locked --manifest-path devkey/Cargo.toml --test codex -- --ignored --nocapture | tee "$work/codex.log"
  grep -Fq 'Codex request_grant: isolated decision, one local verification, retirement and retry recovery passed' "$work/codex.log"
  grep -Fq 'Codex network rounds: three HTTPS cycles, fixed expiry and stale cleanup rejection passed' "$work/codex.log"
  grep -Fxq 'Codex guarded finish: stale id refused during HTTPS, restoration and receipt replay verified.' "$work/codex.log"
  # Keep the blank operator checklist separate from simulation results.
  test "$(wc -l < docs/network-results.csv)" -eq 26
  for target in dns http https socks vpn; do
    for scenario in Deny Finish Revoke Rounds BetweenRevoke; do
      grep -Fxq "Codex preview network.$target $scenario passed" "$work/codex.log"
      awk -F, -v op="network.$target" -v end="$scenario" '
        $1==op && $3==end && $5=="未验收" && NF==15 {found++}
        END{exit found!=1}' docs/network-results.csv
    done
  done
  echo 'Verified all 25 simulated network scenarios through Codex.'
  grep -Fxq 'test codex_discovers_and_calls_devkey ... ok' "$work/codex.log"
)
verify
echo 'Rechecked source, manifest and ZIP after regression tests.'
