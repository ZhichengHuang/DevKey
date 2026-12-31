#!/usr/bin/env bash
# Only run on the trusted Apple Silicon build runner. No Developer ID required.
set -euo pipefail
test "$(uname -m)" = arm64
test "$(git rev-parse HEAD)" = "$GITHUB_SHA"
# The kit is assembled on Linux. Exercise the actual macOS idle sleep
# timeout on this runner. The test keeps a second, still-active assertion
# as a positive control and releases both before continuing.
test "$(uname -s)" = Darwin
power_test=awake::macos::idle_assertion_releases_early_and_times_out_without_ui_polling
cargo test --locked --manifest-path devkey/desktop/Cargo.toml --target-dir "$RUNNER_TEMP/cli" \
  --lib "$power_test" -- --ignored --exact | tee "$RUNNER_TEMP/power.log"
grep -Fxq "test $power_test ... ok" "$RUNNER_TEMP/power.log"
python3 -I checks/project-status.py "$RUNNER_TEMP/cli/debug/devkey"
CARGO_TARGET_DIR="$RUNNER_TEMP/cli" python3 -I .github/kit/check-cloud-setup.py
stage=$(mktemp -d "$RUNNER_TEMP/mac-tools.XXXXXXXX")
out="$RUNNER_TEMP/verified-tools"
mkdir "$out"
cp .github/kit/MAC-TOOLS.md "$stage/README.md"
cp deploy/README.md "$stage/SITE.md"
cp deploy/tunnel/README.md "$stage/TUNNEL.md"
cargo fmt --manifest-path deploy/tunnel/Cargo.toml --check
cargo test --locked --manifest-path deploy/tunnel/Cargo.toml --target-dir "$RUNNER_TEMP/cli"
python3 -I checks/private-bridge.py "$RUNNER_TEMP/cli/debug/devkey"
DEVKEY_TUNNEL_TEST_HELPER="$RUNNER_TEMP/cli/debug/devkey" \
  cargo test --locked --manifest-path deploy/tunnel/Cargo.toml --target-dir "$RUNNER_TEMP/cli" \
  -- --ignored --exact tests::encrypted_preview_gate_follows_actual_service_and_bridge_state
cargo build --locked --manifest-path deploy/tunnel/Cargo.toml --target-dir "$RUNNER_TEMP/cli"
cp deploy/admin/README.md "$stage/ACCOUNTS.md"
cargo build --locked --manifest-path deploy/admin/Cargo.toml --target-dir "$RUNNER_TEMP/cli"
cargo build --locked --offline --manifest-path deploy/Cargo.toml --target-dir "$RUNNER_TEMP/cli"
cp deploy/grant/{REVIEWED,TEAM}.md "$stage/"
cp deploy/grant/README.md "$stage/GRANT.md"
cp deploy/review/README.md "$stage/REVIEW.md"
cp deploy/review/{OIDC.md,devkey-export.yml.example} "$stage/"
cargo build --locked --manifest-path deploy/review/Cargo.toml --target-dir "$RUNNER_TEMP/cli"
cp deploy/stream/README.md "$stage/STREAM.md"
cp LICENSE "$stage/"
printf '%s\n' "$GITHUB_SHA" > "$stage/REVISION"
# Test lock transitions with fixtures. After signature verification the
# packaged CLI and stdio server check metadata without locking the runner.
cargo test --locked --manifest-path devkey/Cargo.toml --target-dir "$RUNNER_TEMP/cli" \
  --example devkey-lock-check | tee "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test locked::mac::session_dictionary_requires_explicit_typed_lock_and_console ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test tests::only_explicit_interactive_observation_by_the_login_user_is_eligible ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test locked::owner_check_hides_foreign_and_invalid_consoles ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test cycle::tests::three_readings_distinguish_file_states_without_claiming_signing_or_ui_access ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test cycle::tests::changed_session_short_lock_relock_and_timeouts_never_return_a_partial_report ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test cycle::tests::each_metadata_read_is_bracketed_by_session_file_and_clock_checks ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test pause::tests::independent_screen_and_keychain_reports_never_imply_readiness ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test pause::tests::wait_needs_initial_lock_and_stable_clear_in_the_same_session ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test pause::tests::timeouts_include_os_calls_and_reject_suspension_or_clock_failure ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::calls_bind_the_original_console_and_never_accept_commands ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::screen_only_mode_rejects_both_keychain_tools_and_never_probes_them ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::one_screen_cannot_start_a_wait_for_the_other_mac ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::idle_watch_detects_a_transient_lock_and_latches_session_loss ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::interruption_is_per_connection_and_never_consumes_or_creates_unlock_waits ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::interruption_reports_lock_or_loss_before_next_status_without_rebinding ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::cancelled_interruption_needs_a_fresh_status_and_never_sends_a_late_reply ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::interval::tests::event_wait_honors_both_deadlines_and_coverage_gaps ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::interval::tests::script_watch_reports_once_and_stops_on_the_original_console ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::watch_cannot_reuse_a_previous_lock_or_see_the_other_console ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::interval::tests::expired_or_interrupted_intervals_never_claim_continuity ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::interval::tests::samples_do_not_extend_the_deadline_or_erase_a_lock ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::screen_only_session_loss_during_wait_requires_a_new_connection ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::signing_wait_is_scoped_bounded_and_consumes_only_a_real_lock_check ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_wait::tests::relock_restarts_stability_without_extending_the_deadline ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test default_file::tests::changed_default_before_or_after_sampling_never_rebinds ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::recheck_requires_full_window_and_catches_final_screen_or_file_relock ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::recheck_does_not_extend_deadline_or_accept_ambiguous_samples ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::joint_recheck_is_opt_in_and_keeps_the_original_scope ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::cycle_requires_a_clear_baseline_and_an_actual_screen_lock ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::cycle_preserves_first_return_and_restarts_stability_on_relock ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::cycle_rejects_lost_context_and_skips_ambiguous_return_samples ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::cycle_only_exposes_one_source_and_consumes_a_failed_attempt ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::default_file_lock_is_independent_of_screen_and_never_claims_signing ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::default_file_modes_are_separate_one_shot_and_ignore_signing_requests ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::review_restarts_on_either_lock_and_excludes_boundary_reads ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::review_never_falls_back_to_a_file_or_a_new_console ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::review_rejects_lost_files_sleep_and_late_samples ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::signing_review_requires_its_own_connection_and_never_reads_the_default_file ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::screen_lock_is_retained_without_ending_the_file_watch ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::missing_or_changing_console_never_attributes_a_lock_to_another_user ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_watch::tests::file_loss_deadlines_and_gaps_never_publish_a_late_lock ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::file_watch_is_opt_in_scoped_and_spent_even_after_interruption ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_wait::tests::failures_and_sleep_never_count_as_a_stable_keychain ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::signing_requires_opt_in_and_never_reads_the_default_or_an_argument ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test signing_policy::tests::separate_sleep_timeout_and_unknown_without_assuming_signing_access ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::policy_only_has_no_desktop_or_default_keychain_access ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::signing_rejects_retargeted_parent_until_reconnect ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::cancelled_wait_consumes_lock_and_does_not_reply_or_replay ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test desktop::tests::stable_clear_preserves_partial_ping_and_never_resumes_input ... ok' "$RUNNER_TEMP/lock-tool.log"
grep -Fxq 'test tests::status_and_wait_never_accept_a_command_or_path ... ok' "$RUNNER_TEMP/lock-tool.log"
cargo test --locked --manifest-path devkey/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --example devkey-paired-check | tee "$RUNNER_TEMP/paired-tool.log"
grep -Fxq 'test paired::preview_check_is_read_only_and_rejects_unbound_or_changed_targets ... ok' "$RUNNER_TEMP/paired-tool.log"
grep -Fxq 'test tests::private_preview_socket_must_belong_to_the_user ... ok' "$RUNNER_TEMP/paired-tool.log"
grep -Fxq 'test preview::signature_must_have_one_matching_identifier_and_one_adhoc_marker ... ok' "$RUNNER_TEMP/paired-tool.log"
cargo build --locked --manifest-path devkey/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --example devkey-lock-check --example devkey-paired-check
cargo test --locked --manifest-path xtask/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --example devkey-signing-trial | tee "$RUNNER_TEMP/trial.log"
grep -Fxq 'test tests::trial_requires_stable_lock_and_original_session ... ok' "$RUNNER_TEMP/trial.log"
grep -Fxq 'test tests::incomplete_or_interrupted_observations_cannot_pass ... ok' "$RUNNER_TEMP/trial.log"
grep -Fxq 'test signing::trial::tests::trial_guard_cancels_before_spawn_or_reaps_during_wait ... ok' "$RUNNER_TEMP/trial.log"
grep -Fxq 'test signing::trial::tests::apple_adhoc_trial_does_not_persist_a_signature ... ok' "$RUNNER_TEMP/trial.log"
cargo build --locked --manifest-path xtask/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --example devkey-signing-trial
cargo test --locked --manifest-path xtask/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --example devkey-signing-check | tee "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test tests::skip_lookup_on_unsafe_files_or_bad_labels_and_discard_stale_results ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test signing::tests::post_exit_pipe_grace_accepts_only_prompt_eof_never_late_output ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test xcode_failure::tests::xcode_keeps_distinct_failures_and_only_reports_known_categories ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test xcode_failure::tests::only_contiguous_failed_invocations_can_supply_a_signer_diagnostic ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test xcode_failure::tests::project_errors_do_not_infer_a_locked_screen_or_keychain ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test xcode_failure::tests::refuse_even_a_late_binary_or_terminal_sequence_in_the_log ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test signing::tests::concurrent_keychain_fixtures_are_isolated_on_the_same_clock_tick ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test signing::tests::identity_diagnostics_are_exact_redacted_and_independent_of_the_listing ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test signing::tests::identity_streams_are_bounded_and_drained_before_trusting_success ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test build_status::tests::discovery_and_invalid_frames_never_touch_the_keychain ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test build_status::tests::console_changes_never_imply_visibility_or_resume_permission ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test build_status::tests::only_one_explicit_empty_call_can_run_the_probe ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test identity_wait::tests::relock_restarts_the_wait_and_only_one_redacted_lookup_follows ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test identity_wait::tests::timeout_lost_sampling_and_cancellation_do_not_launch_a_query ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test identity_wait::tests::cancellation_during_lookup_discards_the_result ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test identity_wait::tests::background_lookup_discards_transient_locks_file_changes_and_sampling_gaps ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test build_review::tests::joint_window_restarts_on_either_lock_and_reports_only_redacted_observations ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test build_review::tests::lost_console_file_deadline_or_cancel_prevents_identity_query ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test build_review::tests::session_changes_and_relocks_discard_the_lookup_even_after_success ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test build_review::tests::transient_relock_during_identity_lookup_discards_a_later_success ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test build_review::tests::lookup_sampling_requires_the_same_console_and_bounded_gaps ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test build_review::tests::transient_keychain_changes_invalidate_review_even_after_a_visible_identity ... ok' "$RUNNER_TEMP/visibility.log"
grep -Fxq 'test build_status::tests::build_review_is_isolated_and_spent_after_cancel ... ok' "$RUNNER_TEMP/visibility.log"
cargo build --locked --manifest-path xtask/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --example devkey-signing-check
cargo build --locked --manifest-path gateway/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --bin devkey-grant-check
cp gateway/README.md "$stage/GATEWAY.md"
cargo build --locked --manifest-path integrations/ui-checkpoints/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --example devkey-ui-rehearse --example devkey-ui-steps
cp integrations/ui-checkpoints/examples/devkey_steps.py "$stage/devkey_steps.py"
cargo test --locked --manifest-path xtask/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --example devkey-xcode-check
cargo build --locked --manifest-path xtask/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --example devkey-xcode-check
cargo test --locked --manifest-path xtask/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --example devkey-xcode-archive -- tests::never_replace_an_existing_archive_or_a_dangling_link
cargo build --locked --manifest-path xtask/Cargo.toml --target-dir "$RUNNER_TEMP/cli" --example devkey-xcode-archive
tools=(devkey-xcode-check devkey-xcode-archive devkey-ui-rehearse devkey-ui-steps devkey-grant-check devkey-signing-check devkey-signing-trial devkey-grant devkey-stream devkey-review devkey-site devkey-accounts devkey-tunnel devkey-lock-check devkey-paired-check)
for tool in "${tools[@]}"; do
  source_dir="$RUNNER_TEMP/cli/debug"
  if [[ "$tool" == devkey-xcode-archive || "$tool" == devkey-xcode-check || "$tool" == devkey-ui-steps || "$tool" == devkey-ui-rehearse || "$tool" == devkey-signing-check || "$tool" == devkey-signing-trial || "$tool" == devkey-lock-check || "$tool" == devkey-paired-check ]]; then source_dir="$source_dir/examples"; fi
  install -m 0755 "$source_dir/$tool" "$stage/$tool"
  codesign --force --sign - --timestamp=none --identifier "dev.devkey.preview.$tool" "$stage/$tool"
done
(
  cd "$stage"
  files=("${tools[@]}" devkey_steps.py LICENSE REVISION README.md SITE.md ACCOUNTS.md TUNNEL.md GATEWAY.md GRANT.md REVIEWED.md TEAM.md STREAM.md REVIEW.md OIDC.md devkey-export.yml.example)
  shasum -a 256 "${files[@]}" > SHA256SUMS
  zip -q -X "$out/DevKey-Tools.zip" SHA256SUMS "${files[@]}"
)
(cd "$out" && shasum -a 256 DevKey-Tools.zip > SHA256SUMS)
check=$(mktemp -d "$RUNNER_TEMP/check-tools.XXXXXXXX")
unzip -q "$out/DevKey-Tools.zip" -d "$check"
(cd "$check" && shasum -a 256 -c SHA256SUMS)
cmp deploy/grant/TEAM.md "$check/TEAM.md"
cmp integrations/ui-checkpoints/examples/devkey_steps.py "$check/devkey_steps.py"
for tool in "${tools[@]}"; do
  test -x "$check/$tool"
  test "$(lipo -archs "$check/$tool")" = arm64
  codesign --verify --strict "$check/$tool"
  codesign -dvvv "$check/$tool" 2>"$RUNNER_TEMP/$tool.sign"
  grep -Fx 'Signature=adhoc' "$RUNNER_TEMP/$tool.sign"
  grep -Fx "Identifier=dev.devkey.preview.$tool" "$RUNNER_TEMP/$tool.sign"
done
DEVKEY_ARCHIVED_CHECKER="$check/devkey-grant-check" cargo test --locked --manifest-path gateway/Cargo.toml \
  --target-dir "$RUNNER_TEMP/cli" --test grants -- --ignored --exact requests::archived_request_checker | tee "$RUNNER_TEMP/checker.log"
grep -Fxq 'test requests::archived_request_checker ... ok' "$RUNNER_TEMP/checker.log"
python3 -I .github/kit/check-xcode.py "$check/devkey-xcode-check"
python3 -I .github/kit/check-lock-tool.py "$check/devkey-lock-check" --runner-status
CARGO_TARGET_DIR="$RUNNER_TEMP/cli" bash .github/kit/check-ui-checkpoints.sh "$check/devkey-lock-check"
PATH="$DEVKEY_CODEX_DIR:$PATH" python3 -I .github/kit/check-ui-review.py "$check/devkey-ui-rehearse" --codex
python3 -I .github/kit/check-desktop-mcp.py "$check/devkey-lock-check"
python3 -I .github/kit/check-desktop-mcp.py "$check/devkey-lock-check" --screen-only
python3 -I .github/kit/check-desktop-mcp.py "$check/devkey-lock-check" --screen-watch
PATH="$DEVKEY_CODEX_DIR:$PATH" python3 -I .github/kit/check-desktop-mcp.py "$check/devkey-lock-check" --codex --default-watch
PATH="$DEVKEY_CODEX_DIR:$PATH" python3 -I .github/kit/check-desktop-mcp.py "$check/devkey-lock-check" --codex --default-review
PATH="$DEVKEY_CODEX_DIR:$PATH" python3 -I .github/kit/check-desktop-mcp.py "$check/devkey-lock-check" --codex --default-cycle
PATH="$DEVKEY_CODEX_DIR:$PATH" python3 -I .github/kit/check-desktop-mcp.py "$check/devkey-lock-check" --codex --signing-cycle
PATH="$DEVKEY_CODEX_DIR:$PATH" python3 -I .github/kit/check-desktop-mcp.py "$check/devkey-lock-check" --codex --screen-only
PATH="$DEVKEY_CODEX_DIR:$PATH" python3 -I .github/kit/check-desktop-mcp.py "$check/devkey-lock-check" --codex --screen-watch
PATH="$DEVKEY_CODEX_DIR:$PATH" python3 -I .github/kit/check-desktop-mcp.py "$check/devkey-lock-check" --codex
python3 -I .github/kit/check-signing-trial.py "$check/devkey-signing-trial"
python3 -I .github/kit/check-signing-failure.py "$check/devkey-signing-check"
PATH="$DEVKEY_CODEX_DIR:$PATH" python3 -I .github/kit/check-signing-status.py "$RUNNER_TEMP/cli/debug/devkey-xtask" "$check/devkey-lock-check" "$check/devkey-signing-check"
PATH="$DEVKEY_CODEX_DIR:$PATH" python3 -I checks/cloud-mcp.py "$check/devkey-grant" --codex --gateway-only
PATH="$DEVKEY_CODEX_DIR:$PATH" python3 -I checks/cloud-mcp.py "$check/devkey-grant" --codex --probe-only
bash .github/kit/check-shipkey-rules.sh "$check/devkey-review"
python3 -I .github/kit/check-paired-tool.py "$check/devkey-paired-check"
python3 -I checks/tunnel.py "$check"
CARGO_TARGET_DIR="$RUNNER_TEMP/cli" python3 -I checks/pair-terminal.py
python3 -I .github/kit/check-tools.py "$check"
(cd "$out" && shasum -a 256 -c SHA256SUMS)
