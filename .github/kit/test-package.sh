#!/usr/bin/env bash
# Run in a fresh runner after assembly, without the assembly step's GH_TOKEN.
# Only test source matching the checked-out commit. Never run a packaged app.
set -euo pipefail
export LC_ALL=C
: "${GITHUB_SHA:?}" "${RUNNER_TEMP:?}"
test "$GITHUB_SHA" = "$(git rev-parse HEAD)"
bash .github/kit/check-build-match.sh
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
unset DEVKEY_EDGE_TEST_DIR DEVKEY_TEST_HELPER DEVKEY_PAIRED_HELPER DEVKEY_PAIRED_TEST
(
  cd "$kit/source"
  # Verify the full D1 script and the extracted provider comparison.
  python3 -I checks/shipkey-issuer.py --check-fixture
  for script in catalog paid remove-catalog remove-paid; do
    test -s "cloud/history/$script.sql"
  done
  # Exercise the isolated install build as soon as the xtask dependencies
  # are cached, before building the larger application crates.
  cargo test --locked --manifest-path xtask/Cargo.toml | tee -a "$work/tests.log"
  grep -Fxq 'test tests::default_desktop_requires_an_explicit_packaging_mode_and_single_flag ... ok' "$work/tests.log"
  grep -Fxq 'test signing::screen::tests::transient_locks_survive_later_clear_without_identifying_the_console ... ok' "$work/tests.log"
  grep -Fxq 'test signing::screen::tests::never_continue_a_trace_across_a_gap_clock_fault_or_session_change ... ok' "$work/tests.log"
  for check in lookup_and_sign_use_one_keychain_without_changing_default_search \
      keychain_read_checks_the_selected_file_on_both_sides_and_skips_search_list \
      no_fallback_on_missing_shared_or_replaced_keychain \
      codesign_classification_ignores_paths_and_requires_consistent_complete_fields \
      codesign_never_classifies_a_truncated_diagnostic_prefix \
      diagnostic_classes_do_not_expose_keys_or_assume_a_locked_screen \
      signing_queries_require_complete_bounded_output_and_hide_private_data \
      signing_query_timeout_reaps_once_even_with_a_valid_prefix_or_closed_pipe \
      signing_process_reaps_on_timeout_and_never_retries_or_echoes_stderr; do
    grep -Fxq "test signing::tests::$check ... ok" "$work/tests.log"
  done
  cargo test --locked --offline --manifest-path xtask/Cargo.toml --example devkey-xcode-archive | tee "$work/archiver.log"
  grep -Fxq 'test tests::archive_request_is_explicit_and_does_not_accept_xcode_options ... ok' "$work/archiver.log"
  grep -Fxq 'test tests::never_replace_an_existing_archive_or_a_dangling_link ... ok' "$work/archiver.log"
  python3 -I checks/xcode-archive.py | tee "$work/archive-flow.log"
  grep -Fxq 'Verified 30 simulated Xcode archive scenarios including relock, identity, cleanup and no overwrite.' "$work/archive-flow.log"
  cargo test --locked --offline --manifest-path xtask/Cargo.toml --example devkey-xcode-check | tee "$work/xcode.log"
  grep -Fxq 'test tests::project_and_workspace_use_fixed_unsigned_build_arguments ... ok' "$work/xcode.log"
  grep -Fxq 'test tests::build_tests_only_changes_the_requested_action_and_never_runs_tests ... ok' "$work/xcode.log"
  grep -Fxq 'test test_manifest::tests::checks_enabled_test_targets_in_binary_and_xml_manifests ... ok' "$work/xcode.log"
  grep -Fxq 'test test_manifest::tests::refuses_missing_invalid_oversized_and_redirected_test_manifests ... ok' "$work/xcode.log"
  grep -Fxq 'test tests::rejects_overrides_actions_and_indirect_project_files ... ok' "$work/xcode.log"
  grep -Fxq 'test tests::timeout_and_command_failure_cannot_report_a_pass ... ok' "$work/xcode.log"
  cargo test --locked --offline --manifest-path xtask/Cargo.toml --example devkey-signing-trial | tee "$work/trial.log"
  grep -Fxq 'test tests::trial_requires_stable_lock_and_original_session ... ok' "$work/trial.log"
  grep -Fxq 'test tests::incomplete_or_interrupted_observations_cannot_pass ... ok' "$work/trial.log"
  grep -Fxq 'test signing::trial::tests::trial_guard_cancels_before_spawn_or_reaps_during_wait ... ok' "$work/trial.log"
  cargo build --locked --offline --manifest-path xtask/Cargo.toml --example devkey-signing-trial
  cargo test --locked --offline --manifest-path xtask/Cargo.toml --example devkey-signing-check | tee "$work/visibility.log"
  grep -Fxq 'test tests::default_selection_loss_on_either_side_discards_the_identity_result ... ok' "$work/visibility.log"
  grep -Fxq 'test build_status::tests::default_file_mcp_names_are_isolated_and_never_accept_selectors ... ok' "$work/visibility.log"
  grep -Fxq 'test tests::exact_visibility_is_redacted_and_never_claims_signing ... ok' "$work/visibility.log"
  grep -Fxq 'test signing::tests::post_exit_pipe_grace_accepts_only_prompt_eof_never_late_output ... ok' "$work/visibility.log"
  grep -Fxq 'test xcode_failure::tests::xcode_keeps_distinct_failures_and_only_reports_known_categories ... ok' "$work/visibility.log"
  grep -Fxq 'test xcode_failure::tests::only_contiguous_failed_invocations_can_supply_a_signer_diagnostic ... ok' "$work/visibility.log"
  grep -Fxq 'test xcode_failure::tests::project_errors_do_not_infer_a_locked_screen_or_keychain ... ok' "$work/visibility.log"
  grep -Fxq 'test xcode_failure::tests::refuse_even_a_late_binary_or_terminal_sequence_in_the_log ... ok' "$work/visibility.log"
  grep -Fxq 'test signing::tests::concurrent_keychain_fixtures_are_isolated_on_the_same_clock_tick ... ok' "$work/visibility.log"
  grep -Fxq 'test signing::tests::identity_diagnostics_are_exact_redacted_and_independent_of_the_listing ... ok' "$work/visibility.log"
  grep -Fxq 'test signing::tests::identity_streams_are_bounded_and_drained_before_trusting_success ... ok' "$work/visibility.log"
  grep -Fxq 'test build_status::tests::discovery_and_invalid_frames_never_touch_the_keychain ... ok' "$work/visibility.log"
  grep -Fxq 'test build_status::tests::console_changes_never_imply_visibility_or_resume_permission ... ok' "$work/visibility.log"
  grep -Fxq 'test build_status::tests::only_one_explicit_empty_call_can_run_the_probe ... ok' "$work/visibility.log"
  grep -Fxq 'test identity_wait::tests::relock_restarts_the_wait_and_only_one_redacted_lookup_follows ... ok' "$work/visibility.log"
  grep -Fxq 'test identity_wait::tests::timeout_lost_sampling_and_cancellation_do_not_launch_a_query ... ok' "$work/visibility.log"
  grep -Fxq 'test identity_wait::tests::cancellation_during_lookup_discards_the_result ... ok' "$work/visibility.log"
  grep -Fxq 'test identity_wait::tests::background_lookup_discards_transient_locks_file_changes_and_sampling_gaps ... ok' "$work/visibility.log"
  grep -Fxq 'test build_review::tests::joint_window_restarts_on_either_lock_and_reports_only_redacted_observations ... ok' "$work/visibility.log"
  grep -Fxq 'test build_review::tests::lost_console_file_deadline_or_cancel_prevents_identity_query ... ok' "$work/visibility.log"
  grep -Fxq 'test build_review::tests::session_changes_and_relocks_discard_the_lookup_even_after_success ... ok' "$work/visibility.log"
  grep -Fxq 'test build_review::tests::transient_relock_during_identity_lookup_discards_a_later_success ... ok' "$work/visibility.log"
  grep -Fxq 'test build_review::tests::lookup_sampling_requires_the_same_console_and_bounded_gaps ... ok' "$work/visibility.log"
  grep -Fxq 'test build_review::tests::transient_keychain_changes_invalidate_review_even_after_a_visible_identity ... ok' "$work/visibility.log"
  grep -Fxq 'test build_status::tests::build_review_is_isolated_and_spent_after_cancel ... ok' "$work/visibility.log"
  cargo build --locked --offline --manifest-path xtask/Cargo.toml --example devkey-signing-check
  python3 -I .github/kit/check-signing-trial.py "$CARGO_TARGET_DIR/debug/examples/devkey-signing-trial"
  python3 -I .github/kit/check-signing-failure.py "$CARGO_TARGET_DIR/debug/examples/devkey-signing-check"
  python3 -I checks/ios-install.py | tee "$work/ios-install.log"
  grep -Fxq 'Verified Xcode log review without console, keychain or tool access.' "$work/ios-install.log"
  grep -Fxq 'Verified 12 default-file identity waits without console access or signing.' "$work/ios-install.log"
  grep -Fxq 'Verified nine default-file CLI and MCP joint waits under simulated locks.' "$work/ios-install.log"
  grep -Fxq 'Verified nine isolated desktop and signing identity waits including delayed desktop recovery.' "$work/ios-install.log"
  grep -Fxq 'Verified 13 joint desktop and keychain packaging cases including transient relocks and session changes.' "$work/ios-install.log"
  grep -Fxq 'Verified nine default desktop packaging cases with pinned identity, no fallback and no retry.' "$work/ios-install.log"
  grep -Fxq 'Verified five Mac packaging waits with separate helper and application signature attempts.' "$work/ios-install.log"
  grep -Fxq 'Verified 8 packaging wait cases with no install, no stale app and no signature retries.' "$work/ios-install.log"
  grep -Fxq 'Verified 8 device prebuild cases without signing, profile lookup or install.' "$work/ios-install.log"
  grep -Fxq 'Verified nine isolated identity waits with blocked interaction, cancellation, EOF, relock and file replacement.' "$work/ios-install.log"
  grep -Fxq 'Verified 16 isolated signing visibility cases without codesign.' "$work/ios-install.log"
  grep -Fxq 'Verified 33 combined CLI and MCP diagnostics under a simulated lock without signing.' "$work/ios-install.log"
  for check in upgrade-team upgrade-prefix upgrade-extra upgrade-group upgrade-release upgrade-signature \
      upgrade-bundle upgrade-no-id upgrade-access upgrade-link upgrade-push upgrade-ok upgrade-apns \
      upgrade-install upgrade-new-id upgrade-changed upgrade-phone upgrade-swap; do
    grep -Fxq "$check passed" "$work/ios-install.log"
  done
  for check in chain-ok chain-query-lock chain-slow-profile chain-slow-identity \
      chain-blocked chain-cancelled chain-failed-lock chain-large-diagnostic chain-diagnostic-path \
      chain-screen-cycle chain-screen-switch chain-screen-busy chain-screen-timeout chain-screen-ok \
      chain-sign-relock chain-sign-unknown chain-sign-swap chain-sign-path chain-sign-large \
      chain-large-identity chain-duplicate-identity chain-initial-lock chain-unknown chain-relock chain-locked chain-swap chain-absent chain-changed; do
    grep -Fxq "$check passed" "$work/ios-install.log"
  done
  for crate in devkey devkey/desktop phone cloud gateway edge deploy deploy/admin deploy/tunnel deploy/catalog deploy/pools deploy/review deploy/grant deploy/stream; do
    args=()
    case "$crate" in devkey/desktop|phone) args=(--lib);; esac
    echo "Testing $crate"
    cargo test --locked --manifest-path "$crate/Cargo.toml" "${args[@]}" | tee -a "$work/tests.log"
  done
  for check in preflight::tests::require_one_available_physical_iphone_with_exact_identifier \
      preflight::tests::simulator_requires_available_iphone_type_and_ios_runtime \
      preflight::tests::checks_each_target_independently_without_disclosing_device_data \
      preflight::tests::signing_query_hints_are_typed_and_never_publish_tool_text \
      preflight::tests::selected_keychain_blocks_identity_checks_only_for_signed_targets \
      preflight::tests::toolchain_versions_match_build_inputs \
      distribution::installed::tests::bundle_digest_pins_exact_release_bytes_and_ignores_copy_metadata \
      distribution::installed::tests::installed_custody_requires_root_and_limits_admin_writes_to_applications \
      distribution::installed::tests::no_follow_open_rejects_stale_file_identity_and_links \
      distribution::installed::tests::verification_rejects_replacement_during_assessment_and_other_install_paths \
      distribution::notary::tests::interruption_keeps_only_id_and_digest_for_read_only_recovery \
      distribution::notary::tests::one_submission_even_with_concurrent_attempts \
      distribution::notary::tests::refuse_untrusted_or_mismatched_records \
      distribution::notary::tests::successful_exit_alone_cannot_authorize_stapling \
      distribution::notary::tests::uncertain_upload_never_retries_or_waits \
      notary_status_refuses_missing_and_extra_arguments_before_apple_calls \
      distribution::installed::preview::maintenance::tests::retirement_round_trip_preserves_the_original_app_and_offline_config \
      distribution::installed::preview::maintenance::tests::retirement_rejects_active_server_recovery_and_untrusted_backups \
      distribution::installed::preview::maintenance::tests::retirement_rechecks_after_late_starts_and_does_not_retry_after_publication \
      distribution::installed::preview::maintenance::tests::retirement_requires_absent_login_items_and_verified_gui_domain \
      preview_install_refuses_external_inputs_and_redirected_homes \
      distribution::installed::preview::tests::preview_installs_once_checks_both_locations_and_detects_drift \
      distribution::installed::preview::tests::preview_never_overwrites_late_targets_or_follows_links \
      distribution::installed::preview::tests::preview_rejects_unsafe_parents_build_errors_and_signature_changes \
      distribution::installed::preview::tests::preview_post_install_error_never_deletes_published_app \
      installed_check_never_accepts_an_alternate_app_or_exposes_invalid_inputs \
      prebuild::tests::private_staging_is_fresh_and_cleaned_after_success_or_failure \
      prebuild::tests::package_wait_requires_two_stable_seconds_after_the_last_lock \
      prebuild::tests::desktop_and_file_require_the_same_clear_window \
      signing::screen::tests::pinned_desktop_never_changes_session_or_crosses_suspend \
      package_wait_is_explicit_and_excludes_install_and_upload \
      prebuild_refuses_unknown_targets_and_external_app_or_command_arguments \
      blocked_preflight_is_machine_readable_private_and_never_builds \
      ios_install_rejects_external_inputs_and_noninteractive_use_before_building \
      ios::tests::development_build_id_is_fresh_preserved_and_cannot_be_preassigned \
      build_id::tests::only_a_canonical_local_build_id_can_be_shown \
      build_id::tests::development_id_card_preserves_all_four_groups_without_actions \
      ios::install::tests::core_device_requires_unique_paired_udid_and_unambiguous_identifier \
      ios::install::tests::only_development_team_and_explicit_phone_are_eligible \
      ios::install::tests::install_never_runs_on_cancel_expiry_or_changed_selection \
      ios::install::tests::install_needs_one_exact_receipt_and_does_not_retry_or_echo_failures \
      ios::install::tests::command_pins_core_device_and_uses_one_app_argument \
      ios::install::tests::core_device_reports_are_private_ephemeral_and_never_silently_replaced \
      private_bridge::tests::socket_restart_preserves_live_and_unrelated_files \
      private_bridge::tests::private_directories_must_be_owned_unlinked_and_restrictive \
      private_bridge::tests::private_probe_rejects_ambiguous_or_encoded_http_replies \
      site::tests::private_socket_option_cannot_choose_an_arbitrary_file_or_escape_yaml \
      site::tests::socket_origins_are_exact_private_and_separate_from_the_control_socket \
      tests::requires_successful_local_receipt_in_exact_mode \
      tests::private_reads_refuse_links_permissions_and_oversize \
      tests::planned_online_checks_stop_on_plan_changes_and_do_not_forward_credentials \
      compare_accounts_distinguishes_worker_template_and_revision_conflicts \
      compare_accounts_detects_rewritten_migrations_even_when_both_packages_agree \
      offline_accounts_revision_preserves_bindings_and_requires_explicit_policy \
      offline_accounts_revision_rejects_conflicts_nested_output_and_source_changes \
      offline_accounts_plan_verifies_both_modes_and_preserves_existing_files \
      offline_accounts_plan_refuses_wrong_pins_drift_and_nonempty_or_empty_destinations \
      offline_accounts_plan_checks_all_files_and_excludes_scratch_overrides \
      offline_accounts_plan_concurrent_publication_has_one_winner \
      compare_accounts_rejects_unpinned_or_unsafe_inputs_without_disclosure \
      first_install::tests::only_the_target_user_can_observe_the_exact_reviewed_network \
      policy_network::tests::every_target_must_match_and_observation_details_stay_private \
      candidate_network_cli_is_read_only_and_rejects_unreviewed_inputs \
      tunnel_login::tests::only_confirmed_absence_in_the_login_domain_counts \
      services::tunnel_login::tests::file_check_is_mode_specific_and_never_follows_links \
      recovery::lookup::tests::desktop_lookup_requires_explicit_round_and_resets_on_selection \
      recovery::lookup::tests::lookup_discards_late_results_even_after_restoring_the_original_input \
      recovery::lookup::tests::overview_lookup_forgets_inputs_on_mode_change_and_preserves_emergency_stop \
      services::readback::tests::lookup_requires_strict_round_proof_and_keeps_markers_private \
      services::readback::tests::lookup_distinguishes_simulation_terminal_state_and_current_settings \
      services::readback::tests::lookup_rejects_malformed_or_conflicting_recovery_evidence \
      recovery::lookup::tests::desktop_lookup_requires_input_and_clears_a_stale_result \
      recovery::tests::live_recovery_names_only_valid_targets_and_distinguishes_simulation \
      confirmations_are_bounded_and_never_reactivate_ended_sessions \
      rollback_latches_stop \
      cli_stop_requires_a_clear_journal_even_after_a_clean_response \
      pause_retry_after_stop_persists_without_reopening_the_service \
      stop_maintenance_verifies_revoked_pair_and_detects_consistent_history_rollback \
      services::tests::removal_rechecks_after_bridge_detach_even_when_retrying_without_a_bridge \
      services::removal::tests::removal_checks_original_session_and_requires_a_complete_fresh_receipt \
      services::removal::tests::removal_cannot_reconnect_or_ignore_late_recovery_records \
      services::removal::tests::pending_registration_requires_absence_before_and_after_bridge_removal \
      services::maintenance::tests::combined_inspects_both_modes_and_never_clears_a_partial_result \
      services::maintenance::tests::unknown_registration_keeps_recovery_and_bridge_evidence_visible \
      services::maintenance::tests::changing_registration_during_inspection_requires_a_recheck \
      services::maintenance::tests::maintenance_never_clears_unknown_or_manually_started_services \
      pair::tests::terminal_cells_decode_to_exact_iphone_link \
      pair::tests::refuses_changed_identity_failed_route_and_noncanonical_output \
      verify::tests::https_checks_pin_host_route_mode_and_receipt_schema \
      verify::tests::new_signed_read_excludes_old_null_ambiguous_and_late_samples \
      verify::tests::clock_divergence_or_sleep_stops_observation \
      site::tests::dedicated_bridge_host_matches_the_verified_custom_route \
      tests::fixed_connector_has_no_inherited_tunnel_or_proxy_options \
      site::tests::dedicated_connector_rejects_mixed_plans_and_rechecks_the_route \
      site::tests::selected_hosts_bind_the_tunnel_worker_firewall_and_admin_check \
      site::tests::reject_ambiguous_hosts_and_out_of_zone_routes_before_writing; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  # Keep the stop session open across a real, isolated preview restart.
  cargo build --locked --offline --manifest-path devkey/Cargo.toml --bin devkey
  python3 -I checks/network-watch.py "$CARGO_TARGET_DIR/debug/devkey"
  bash devkey/check-removal.sh "$CARGO_TARGET_DIR/debug/devkey" | tee "$work/removal.log"
  echo 'Verified Apple preflight targets, redacted reports and separate custom subdomains.'
  # Use the archived accounts ZIP as data. The phone UI runs headlessly
  # with a test-only key. No production identity or deployment is available.
  cargo build --locked --offline --manifest-path deploy/review/Cargo.toml
  (
    export DEVKEY_REVIEW_BIN="$CARGO_TARGET_DIR/debug/devkey-review"
    bash .github/kit/check-shipkey-rules.sh "$DEVKEY_REVIEW_BIN"
    export DEVKEY_REVIEW_ZIP="$kit/DevKey-accounts.zip"
    export DEVKEY_REVIEW_DIR="$work/accounts-review"
    DEVKEY_REVIEW_SHA=$(awk '$1=="DevKey-accounts.zip"{print $2}' "$kit/BUILDS")
    export DEVKEY_REVIEW_SHA
    [[ "$DEVKEY_REVIEW_SHA" =~ ^[0-9a-f]{40}$ ]]
    inner_sha=$(awk '$2=="./DevKey-accounts.zip"{print $1}' "$kit/SHA256SUMS")
    pinned=("$DEVKEY_REVIEW_SHA" "$inner_sha" "$DEVKEY_REVIEW_ZIP")
    trial=(example.org "$work/new-accounts"
      --accounts stage-worker stage-db 5af7c798-bbdc-4a71-9a11-d3c2e1b81bd2 28170
      --subdomain join --registration approved)
    "$DEVKEY_REVIEW_BIN" prepare-accounts "${pinned[@]}" "${trial[@]}" | jq -e '
      .prepared and .host == "join.example.org" and .registration == "approved" and
      .packageFiles == 12 and .databaseChecked == false and .deploymentAuthorized == false and .cloudChanged == false'
    "$DEVKEY_REVIEW_BIN" check-accounts "${pinned[@]}" "${trial[@]}" | jq -e '.prepared == false'
    (cd "$work/new-accounts/accounts" && sha256sum --check --quiet SHA256SUMS)
    test -f "$work/new-accounts/accounts/wrangler.toml"
    touch "$work/new-accounts/accounts/migrations/0005_unexpected.sql"
    if "$DEVKEY_REVIEW_BIN" check-accounts "${pinned[@]}" "${trial[@]}" > "$work/extra-out" 2> "$work/extra-err"; then
      exit 1
    fi
    test ! -s "$work/extra-out"
    grep -Fq 'Offline accounts verification failed' "$work/extra-err"
    echo 'Verified offline site preparation from the pinned Worker and rejection of an extra migration.'
    "$DEVKEY_REVIEW_BIN" compare-accounts "${pinned[@]}" "${pinned[@]}" > "$work/comparison.json"
    python3 -I - "$work/comparison.json" "$inner_sha" <<'PYTHON'
import json, sys
with open(sys.argv[1], encoding='utf-8') as stream:
    check = json.load(stream)
assert check['current'] == check['candidate']
assert check['current']['sha256'] == sys.argv[2]
assert check['current']['migrationMismatches'] == check['changedFiles'] == []
assert check['expectedMigration'] == '0004_catalog_grants.sql'
assert check['databaseChecked'] is check['deploymentAuthorized'] is check['stop'] is False
print('Verified offline accounts comparison against the archived Worker and four migrations.')
PYTHON
    cargo test --locked --offline --manifest-path phone/Cargo.toml --lib offline_review_with_cli \
      -- --ignored --nocapture | tee -a "$work/tests.log"
    # Run a second review with the same archived inputs. Only test code
    # supplies the challenge signer and the in-memory provider.
    DEVKEY_TEST_STAGE_PHONE=$(cargo test --offline --locked --manifest-path phone/Cargo.toml \
      --lib --no-run --message-format=json | jq -er 'select(.executable != null)|.executable')
    export DEVKEY_TEST_STAGE_PHONE
    cargo test --offline --locked --manifest-path deploy/review/Cargo.toml --bin devkey-review \
      phone_stages_only_reviewed_bytes_after_durable_consumption -- --ignored --nocapture | tee -a "$work/tests.log"
    set -- "$DEVKEY_REVIEW_DIR"/*.zip
    test "$#" = 1
    cmp "$1" "$DEVKEY_REVIEW_ZIP"
  )
  for check in release::tests::offline_review_with_cli \
      offline_list_rejects_ambiguous_sites_mixed_keys_and_incomplete_copies \
      offline_list_emits_only_pending_requests_and_no_partial_output \
      offline_list_rejects_conflicting_gate_identity \
      release::tests::queue::offline_list_selection_resets_consent_and_only_signs_the_displayed_item \
      release::tests::queue::offline_list_invalid_expired_or_backgrounded_never_leaves_controls \
      release::tests::staging_uses_distinct_consent_and_binds_every_cloud_resource \
      oidc::tests::phone_stages_only_reviewed_bytes_after_durable_consumption \
      cloudflare::recovery::tests::lost_issue_recovers_by_exact_identity_without_repeating_upload \
      cloudflare::recovery::tests::incomplete_inventory_and_ambiguous_or_changed_tokens_never_delete \
      cloudflare::recovery::tests::unconfirmed_delete_stays_pending_and_never_changes_upload \
      cloudflare::tests::issuer_never_signs_worker_requests_and_only_versions_can_be_written \
      cloudflare::tests::single_worker_only_no_fallback_and_cleanup_on_every_known_issue \
      release::tests::release_page_signs_only_the_reviewed_artifact_offline \
      release::tests::release_countdown_removes_expired_controls \
      release::tests::release_background_and_late_signature_leave_no_decision \
      state::tests::signature_binds_every_review_field_and_decision \
      state::tests::expiry_is_bounded_by_both_windows_and_rejects_clock_rollback \
      request_refuses_wrong_revision_inventory_and_conflicting_headers \
      failed_publication_cannot_rearm_or_overwrite \
      interrupted_writes_distinguish_unspent_state_from_spent_export \
      open_recovers_the_original_request_but_never_the_signature \
      mismatched_file_run_and_attempt_leave_the_approval_unspent \
      concurrent_processes_accept_one_decision_and_publish_one_exact_copy; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  echo 'Verified phone consent, OIDC proof, exact Worker modules, cleanup and no replay with a simulated provider.'
  echo 'Verified interrupted token recovery, read-only audit, revalidation, locking and unchanged approval with simulated Cloudflare.'
  echo 'Verified one reviewed accounts ZIP, expiry, rollback and concurrent export refusal.'
  for check in github::tests::verified_package_uses_two_matching_run_snapshots_and_the_inner_digest \
      github::tests::changed_run_fork_rerun_and_non_main_sources_are_refused \
      github::tests::artifact_identity_expiration_and_run_are_bound_before_unpacking \
      github::tests::exact_github_digest_alone_cannot_authorize_other_contents \
      github::tests::incomplete_or_unavailable_api_never_counts_as_a_match \
      github::tests::pinned_gate_cannot_downgrade_or_export_a_different_origin \
      github::tests::bounded_metadata_get_refuses_stale_redirected_encoded_and_large_replies \
      oidc::callback::tests::callback_rejects_ambiguous_auth_routes_and_bodies \
      oidc::tests::oidc_rejects_wrong_keys_claims_and_replayed_challenges \
      oidc::tests::loopback_proof_requires_live_approval_and_exact_export \
      oidc::tests::export_acknowledges_only_a_durable_copy_and_respects_concurrent_cancel \
      oidc_gate_requires_a_separate_receiver_and_forbids_legacy_exports \
      mode_and_repository_pin_are_fixed_without_contacting_github; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  python3 -I .github/kit/check-oidc.py
  echo 'Verified GitHub origin fixtures, snapshot consistency and refusal of offline downgrade.'
  # Use a private SQLite test double before exercising the local Worker below.
  cargo build --locked --offline --manifest-path deploy/Cargo.toml
  cargo build --locked --offline --manifest-path deploy/admin/Cargo.toml
  for check in site_link::tests::account_qr_decodes_only_the_verified_address \
      site_link::tests::account_site_links_only_carry_a_canonical_dns_host \
      https::tests::public_paths_require_two_exact_anonymous_rejections \
      https::tests::all_routes_cover_the_firewall_and_stop_on_the_first_mismatch \
      https::tests::changed_plan_stops_before_between_and_after_public_requests \
      devices::tests::device_list_requires_exact_target_count_and_unique_public_ids \
      devices::tests::paid_text_review_requires_complete_registered_flags_and_separate_pin \
      devices::tests::reviewed_device_binds_owner_database_mode_and_site_keys \
      tests::approval_checks::review_orders_private_list_and_counts_unlisted_windows \
      tests::approval_checks::review_rejects_wrong_site_bad_list_and_inconsistent_snapshot \
      tests::approval_checks::cancellation_matches_exact_window_account_and_deployment \
      tests::enrolled_changes_require_the_same_verified_key_before_during_and_after_write \
      tests::logout_all_requires_exact_revocations_and_an_enabled_empty_account \
      tests::inspection_refuses_incomplete_inconsistent_or_untrusted_results \
      tests::inspection_uses_one_fixed_aggregate_query_with_the_packaged_definitions \
      tests::restore_distinguishes_missing_rows_and_remaining_session_or_approval \
      tests::restore_requires_closed_plan_and_canonical_expected_totals; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  for check in roster_matches_site_and_public_keys_independent_of_row_order \
      roster_rejects_swapped_status_keys_and_wrong_site_with_equal_totals \
      roster_requires_complete_bounded_canonical_input_and_consistent_response \
      roster_uses_one_static_query_without_input_or_session_credentials; do
    grep -Fxq "test tests::roster_checks::$check ... ok" "$work/tests.log"
  done
  grep -Fxq 'test tests::history_backlog_is_bounded_read_only_and_reports_no_row_contents ... ok' "$work/tests.log"
  python3 -I .github/kit/check-accounts.py | tee "$work/check-accounts.log"
  grep -Fxq 'Verified bounded read-only history backlog checks for catalog and paid queues.' "$work/check-accounts.log"
  for check in grants::tests::reviewed_request_binds_prompt_budget_and_purpose \
      control::tests::recovery_requires_an_inactive_drained_gateway \
      cleanup::tests::cleanup_rejects_mismatched_and_inconsistent_reports \
      inbox::tests::sealed_review_binds_site_row_target_and_key \
      inbox::tests::review_storage_hides_length_and_plain_hash \
      sessions::tests::older_pages_require_boundaries_counts_and_a_distinct_visible_label \
      readiness::tests::check_cannot_register_login_or_switch_site \
      readiness::tests::only_active_windows_apply_to_unregistered_users_under_approved_policy \
      account::readiness::tests::registration_check_is_one_explicit_read_and_hides_on_expiry_or_dismissal \
      account::readiness::tests::no_login_fallback_for_unknown_stale_or_mismatched_readiness \
      account::manage::tests::older_session_pages_revoke_only_the_confirmed_row_and_return_to_latest \
      account::manage::tests::older_sessions_reject_stale_boundaries_and_wrong_receipts \
      account::manage::tests::older_sessions_hide_on_background_and_reject_labels_from_any_page \
      account::grants::tests::signed_in_account_ignores_site_links \
      account::site_link::tests::only_an_idle_empty_panel_can_preview_a_site_and_fill_never_connects \
      account::site_link::tests::site_paste_requires_exact_input_and_clears_on_dismissal \
      account::grants::saved::tests::bounded_slots_reject_session_owner_scope_and_time_changes \
      account::grants::tests::fish_catalog_review_binds_public_ids_to_the_singular_route \
      account::grants::tests::unclaimed::paid_unclaimed_paging_and_background_never_send_decisions \
      account::grants::tests::unclaimed::paid_receipt_recovery_has_no_prompt_or_fabricated_code_and_only_uses_stream_status \
      account::grants::tests::unclaimed::opening_an_unclaimed_receipt_is_offline_and_withdrawal_needs_two_taps \
      account::grants::tests::unclaimed::unclaimed_pages_never_accept_swaps_or_fall_back_to_pending \
      account::grants::tests::unclaimed::unclaimed_pages_clear_on_navigation_background_and_expiry \
      account::grants::tests::finance::separate_signatures_and_metadata_only \
      account::grants::tests::finance::owner_link_requires_independent_pin_and_current_offer \
      account::grants::tests::finance::handoff_cannot_replace_a_draft_or_outlive_the_receipt \
      account::grants::tests::finance::reject_wrong_session_pin_member_and_expiry \
      account::grants::tests::cosign::distinct_owner_confirmation_and_denial \
      account::tests::other_sessions_require_confirmation \
      account::grants::tests::recent::declarations::retention_is_per_approval_and_defaults_off \
      account::grants::tests::recent::declarations::only_the_matching_receipt_reveals_details_without_a_new_request \
      account::grants::tests::recent::declarations::declaration_hides_on_interruption_and_expires_with_its_receipt \
      account::grants::tests::recent::declarations::late_approval_after_background_does_not_restore_a_declaration \
      account::grants::tests::recent::saved_cloud_receipts_keep_separate_tickets_and_require_fresh_withdrawal \
      account::grants::tests::recent::saved_receipts_clear_on_background_expiry_or_manual_removal_without_requests \
      account::grants::tests::recent::saved_receipt_expiry_does_not_close_a_new_paid_review \
      account::grants::tests::recent::matching_ticket_text_never_merges_paid_and_catalog_or_drops_unknown_results \
      account::grants::tests::catalog_receipt_is_bound_to_the_visible_request_and_scope \
      account::grants::tests::uncertain_catalog_decision_checks_only_the_original_ticket_without_resigning \
      account::grants::tests::paid_status_clears_prompt_and_never_confirms_a_spent_or_swapped_ticket \
      chat::reviewed_scope_is_exact_for_both_revocation_sources \
      chat::reviewed_ticket_requires_the_exact_canonical_body \
      account::grants::tests::ark_paid_review_binds_beijing_route_and_requires_paid_inbox \
      account::grants::tests::paid_review_requires_matching_inbox_and_visible_terms \
      read::enroll::tests::invite_seed_stays_local_and_proofs_bind_both_keys \
      read::enroll::tests::enrollment_confirmation_matches_the_exact_operation_device_and_nonce \
      read::tests::paid_client_rejects_tokens_swaps_and_extra_fields \
      grants::tests::catalog_routes_have_distinct_scoped_approvals \
      catalog_only_presets_are_fixed_and_separate_from_phone_proofs \
      fish_grant_only_matches_the_fixed_voice_catalog \
      fish_filters_private_unlisted_samples_and_author_metadata_before_returning_ids \
      ark_catalog_binds_region_path_and_filters_provider_metadata \
      elevenlabs_accepts_one_grant_and_only_for_its_own_catalog \
      elevenlabs_accepts_bounded_object_arrays_and_only_returns_ids \
      cloud_setup::tests::inventory_names_never_select_or_merge_resources \
      cloud_setup::tests::inventory_checks_the_whole_set_before_preparing_any_installation \
      cloud_setup::tests::plans_for_six_platforms_are_public_pinned_and_offline \
      mcp::codex::tests::codex_profile_tracks_explicit_stdio_scope_without_starting_a_client \
      mcp::codex::tests::codex_check_rejects_drift_and_duplicate_keys_even_if_the_last_value_matches \
      gemini::tests::gemini_requires_exact_literal_paths_and_explicit_tool_sets \
      gemini::tests::gemini_refuses_config_drift_duplicates_and_hidden_authority \
      cloud_setup::tests::cloud_route_binds_the_profile_and_all_catalog_provider_paths \
      catalog_models_validate_qualified_names_and_page_shapes \
      cloud_setup::tests::probe_never_contacts_an_unpinned_site_or_device \
      cloud_setup::tests::cloud_client_pin_binds_route_owner_and_original_device \
      read::tests::grant_client_limits_qualified_models_to_reviewed_provider \
      grants::tests::cloud_client_signature_and_pickup_cannot_cross_sites \
      grants::tests::cloud_catalog_token_is_strictly_scoped_and_time_bounded \
      grants::tests::client_fingerprint_preserves_the_original_cli_format \
      read::locator::tests::paid_qr_and_link_match_one_claim_without_prompt_or_pickup \
      account::grants::tests::locator::generation_link_rechecks_content_model_limit_and_device_before_display_and_signing \
      account::grants::tests::locator::generation_link_requires_separate_lookup_and_explicit_billing_decision \
      account::grants::tests::locator::generation_link_rejects_other_accounts_types_and_late_replies \
      grants::link::tests::catalog_links_are_canonical_account_specific_untrusted_filters \
      read::catalog::tests::lookup_link_matches_only_the_current_submitted_catalog_without_mutations \
      read::catalog::tests::session_review_requires_the_original_submitted_receipt_under_lock \
      mcp::tests::watch_rejects_invalid_check_limits_without_polling_or_preserving_read_access \
      mcp::tests::review_link_requires_this_submission_and_does_not_spend_the_request_guard \
      mcp::tests::review_link_expires_on_either_clock_and_rejects_another_id \
      account::grants::tests::locator::pasted_catalog_link_drops_late_results_after_background \
      account::grants::tests::locator::delivered_catalog_link_never_fetches_or_signs_and_never_replaces_a_draft \
      account::grants::tests::locator::catalog_link_is_bound_to_the_active_account_before_any_network_request \
      account::grants::tests::locator::catalog_link_rechecks_the_full_request_before_display_and_signature \
      account::grants::tests::locator::catalog_link_requires_manual_confirmation_to_approve_or_deny \
      grants::invitations::tests::invitation_signature_covers_device_session_scope_and_deadline \
      account::invitations::tests::registered_device_can_open_history_without_revoking_the_visible_device \
      account::invitations::tests::history_rejects_wrong_session_owner_target_or_order_and_clears_in_background \
      account::invitations::tests::invitation_preflight_rejects_swaps_and_never_falls_back_to_legacy_creation \
      account::invitations::tests::invitation_preflight_requires_fresh_confirmation_and_clears_on_background \
      account::invitations::tests::local_device_filter_never_sends_a_pin_or_falls_back_to_a_different_device \
      account::invitations::tests::filtered_device_rechecks_the_selected_record_and_refuses_a_swapped_device \
      account::grants::tests::pinned::pinned_lookup_requires_both_fields_and_forgets_them_on_background \
      account::grants::tests::pinned::pinned_lookup_rejects_same_name_device_and_route_swaps_before_display \
      account::grants::tests::pinned::pinned_decision_checks_client_again_before_signing \
      account::grants::tests::pinned::pinned_lookup_signs_only_the_reviewed_request_after_confirmation \
      account::grants::tests::exact_lookup_rejects_swapped_claims_without_fallback_or_signing \
      account::grants::tests::lookup_is_explicit_scope_bound_and_cleared_on_background \
      account::grants::tests::catalog_review_signs_exact_site_session_and_confirmation \
      account::grants::tests::catalog_review_drops_wrong_owner_background_expiry_and_swapped_ack \
      read::tests::grant_client_rejects_mismatched_identity_audience_and_expiry \
      read::tests::gateway_marker_is_exact_and_never_echoes_untrusted_data \
      read::tests::gateway_check_only_gets_the_marker_without_a_key_or_redirect \
      read::tests::grant_client_never_echoes_provider_fields \
      read::tests::retirement_pins_the_full_catalog_ticket_and_enrollment \
      read::tests::enrollment_requires_independently_pinned_owning_site_and_key; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  cargo build --locked --offline --manifest-path deploy/grant/Cargo.toml
  python3 -I .github/kit/check-grant-client.py
  python3 -I .github/kit/check-cloud-setup.py --install
  python3 -I checks/cloud-mcp.py "$CARGO_TARGET_DIR/debug/devkey-grant" --codex
  for check in mcp::tests::offline_summary_preserves_guards_and_reports_only_process_budgets \
      mcp::tests::offline_summary_does_not_create_an_enrollment_offer \
      read::catalog::tests::outcome_matches_only_the_saved_request_without_reopening_it \
      read::catalog::tests::local_summary_authenticates_the_record_without_exposing_a_locator \
      mcp::tests::enrollment_probe_is_explicit_pinned_and_spent_before_io \
      mcp::tests::enrollment_expiry_blocks_a_previously_issued_request_guard \
      mcp::tests::enrollment_requires_matching_account_then_gateway_before_one_submission \
      mcp_input::tests::cancelled_wait_drains_racing_decision_and_requires_separate_ack \
      mcp_input::tests::wait_keeps_partial_host_frames_bounded_across_decisions \
      mcp_input::tests::wait_rejects_ambiguous_ids_and_excess_backlog \
      wait_cancel_preserves_mac_and_grant_tasks_but_eof_ends_them \
      services::tests::mode_is_explicit_in_mcp \
      grant_guards_bind_idle_connection_targets_and_deadline \
      grant_guards_expire_on_sleep_disconnect_and_failed_audit \
      grant_declaration_binds_the_signed_verification_and_cannot_change_the_profile \
      tasks::tests::grant_card_shows_declarations_only_for_local_verification \
      tests::reader::overview::declarations::grant_declaration_is_reviewed_offline_then_verified_against_the_same_receipt \
      grant_profiles_require_explicit_selection_and_keep_one_signed_target \
      grant_lookup_is_pending_only_and_tracks_the_exact_revision \
      tickets::declared_task_and_spend_are_bound_to_the_signed_request_and_never_edited \
      tickets::invalid_declarations_never_create_a_ticket_or_silently_drop_the_amount \
      tickets::disclosure_budget_preserves_space_for_a_full_encrypted_inbox \
      tasks::tests::task_card_only_attaches_a_valid_declaration_with_a_matching_code \
      tests::signed_declaration_survives_phone_inbox_and_cannot_override_the_target \
      tests::phone_distinguishes_gateway_tokens_from_mac_commands \
      round_guard::tests::strict_round_checks_bind_mode_pin_operation_and_first_deadline \
      round_guard::tests::clock_loss_or_suspend_invalidates_elapsed_time \
      round_guard::tests::incomplete_and_oversized_frames_cannot_start_a_test \
      round_guard::tests::rejected_initial_sample_never_constructs_action_or_retries \
      round_guard::tests::action_cannot_advance_during_an_unconfirmed_readback \
      round_guard::tests::monitor_samples_a_long_step_then_checks_again_after_completion \
      round_guard::tests::successful_action_requires_a_distinct_final_readback \
      round_guard::tests::revoked_round_drops_pending_future_without_replaying \
      round_guard::tests::dropped_service_and_budget_exhaustion_never_report_success \
      grant_mcp_cannot_switch_protocols_or_keep_an_abandoned_request codex_to_bridge_and_back; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  for file in devkey/codex/config.example.toml devkey/codex/grant.example.toml devkey/codex/grant-profiles.example.toml devkey/tests/system.rs; do
    grep -Fxq 'tool_timeout_sec = 60' "$file"
  done
  echo 'Verified MCP cancellation, input closure, late signatures and Codex timeouts.'
  for check in review::foreground_deadline_uses_earlier_clock_and_rejects_invalid_windows \
      sites::tests::entire_inbox_must_be_bounded_and_unique_before_selection \
      sites::tests::decision_target_rejects_stale_controls_even_when_the_id_is_unchanged \
      tests::reader::overview::decision_destination_follows_only_the_selected_mac_for_identical_projects \
      tests::reader::picking_similar_requests_only_denies_the_selected_full_id \
      tests::reader::overview::pasted_hint_never_switches_macs_or_queries_another_inbox \
      tests::reader::lookup::applied_then_revoked_link_does_not_restore_or_confirm_the_network \
      tests::reader::lookup::approved_and_spent_links_are_read_only_and_never_claim_success \
      tests::reader::lookup::expired_lookup_distinguishes_authority_expiry_from_local_clock_and_absence \
      tests::reader::lookup::inbox_deadline_drops_late_lookup_and_never_retries \
      tests::reader::lookup::inbox_failures_never_advertise_empty_or_show_server_errors \
      tests::reader::lookup::inbox_rejects_unknown_states_and_impossible_operation_counts \
      tests::reader::overview::link_read_discards_reply_when_saved_pairing_disappears \
      tests::reader::paste::invalid_pastes_never_contact_mac_or_fall_back \
      tests::reader::paste::paste_clears_on_cancel_settings_and_background \
      tests::reader::paste::pasted_codex_hint_only_reads_one_inbox_then_requires_selection \
      tests::reader::paste::pasted_hint_drops_late_inbox_after_background \
      tests::reader::paste::stale_paste_cannot_display_a_similar_request \
      tests::reader::foreground_background_clears_controls_until_explicit_refresh \
      tests::reader::foreground_background_keeps_sent_decision_and_revocation_available \
      tests::reader::combined::multi_site_equal_tickets_require_the_originating_session_and_explicit_signature \
      tests::reader::combined::multi_site_rejects_duplicate_login_and_keeps_logout_local_to_one_origin \
      tests::reader::combined::multi_site_late_reads_foreign_pages_and_shortest_session_never_open_a_review \
      tests::reader::combined::history_pages_use_only_the_selected_site_and_never_issue_a_decision \
      tests::reader::combined::history_rejects_foreign_replayed_and_malformed_responses \
      tests::reader::combined::history_clears_on_interruption_expiry_and_late_reply \
      tests::reader::combined::multi_site_combined_overview_contacts_only_the_active_cloud_account \
      tests::reader::combined::standalone_inbox_paginates_without_mac_and_requires_a_confirmed_decision \
      tests::reader::combined::standalone_inbox_never_reads_paired_macs_or_opens_changed_entries \
      tests::reader::combined::standalone_inbox_discards_late_reads_after_close_background_or_expiry \
      tests::reader::combined::paging_both_queues_reloads_reversed_boundaries_and_reviews_the_exact_later_ticket \
      tests::reader::combined::invalid_page_transitions_discard_both_pages_without_fallback \
      tests::reader::combined::paging_never_extends_the_original_snapshot_or_restarts_after_interruption \
      tests::reader::combined::only_a_confirmed_decision_signs_the_selected_cloud_entry \
      tests::reader::combined::selecting_the_second_cloud_entry_reads_only_that_ticket_before_review \
      tests::reader::combined::changed_cloud_entries_never_fall_back_to_the_queue_head \
      tests::reader::combined::untrusted_cloud_pages_cannot_enable_detail_or_decision \
      tests::reader::combined::interrupted_lists_and_details_never_reappear \
      tests::reader::combined::combined_counts_require_a_tap_and_leave_each_authority_unchanged \
      tests::reader::combined::unknown_and_unbound_counts_never_appear_as_zero \
      tests::reader::combined::late_counts_do_not_survive_interruption_or_reopen_an_account \
      tests::reader::combined::short_login_bounds_the_combined_snapshot \
      overview::tests::only_bound_consistent_replies_contribute_counts_and_limited_codes \
      tests::reader::overview::interruption_cancels_remaining_reads_and_never_resumes \
      tests::reader::overview::pairing_change_during_read_discards_the_snapshot_and_stops \
      tests::reader::overview::stopped_macs_are_not_counted_as_empty_or_pending \
      tests::reader::overview::summary_never_grants_and_selected_mac_needs_a_fresh_read \
      overview::shortcuts::tests::shortcut_deadline_uses_both_clocks_and_original_snapshot_limit \
      overview::shortcuts::tests::shortcut_never_uses_an_ambiguous_label_even_beyond_the_visible_three \
      tests::reader::overview::shortcut_targets_only_the_original_mac_and_scope_after_manual_refresh \
      overview::shortcuts::tests::shortcut_pages_prioritize_expiry_and_ignore_stale_offsets \
      tests::reader::overview::shortcut_paging_reaches_all_32_requests_offline_before_one_targeted_refresh \
      tests::reader::overview::shortcut_paging_never_extends_the_snapshot_or_survives_a_pairing_change \
      tests::reader::overview::shortcut_never_falls_back_on_revision_or_replacement \
      tests::reader::overview::shortcut_drops_expired_snapshots_and_changed_saved_pairings \
      tests::reader::combined::combined_shortcut_clears_cloud_list_and_only_refreshes_selected_mac \
      tests::reader::overview::timeout_is_partial_late_results_are_discarded_and_snapshot_expires \
      tests::reader::foreground_cancelled_refresh_cannot_replace_a_newer_inbox \
      tests::reader::foreground_expiry_during_signing_discards_signature_before_transport \
      tests::reader::foreground_expiry_requires_reselection_even_for_one_remaining_request \
      tests::reader::foreground_wait_reads_authenticated_inbox_and_leaves_grant_pending; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  echo 'Verified foreground deadlines, late refresh cancellation and signed decision continuity.'
  # Require the scoped readback and phone UI checks to run, even if a
  # future test filter, ignore marker or rename changes test discovery.
  for check in confirmation::history::tests::bounds_same_code_entries_by_signed_decision_and_site \
      confirmation::history::tests::newer_signed_decision_disables_only_its_own_history_tracker \
      tests::reader::tracking::interrupted_history_tracking_requires_a_new_selection_and_drops_late_results \
      tests::reader::tracking::lost_approval_can_be_followed_from_pending_filter_without_resigning \
      tests::reader::tracking::older_network_approval_can_be_followed_without_moving_the_shortcut \
      confirmation::history::tests::lookup_and_duplicate_packets_cannot_extend_either_deadline \
      tests::reader::history_expires_and_browsing_clears_pending_controls \
      tests::reader::history_never_substitutes_an_old_receipt_after_cancelled_signing \
      confirmation::history::tests::retained_history_requires_every_binding_field_and_prunes_forgotten_sites \
      tests::reader::overview::declarations::retained_history_declaration_opt_in_cannot_restore_earlier_records \
      tests::reader::overview::declarations::retained_history_declaration_is_private_to_one_row_and_purged_across_macs \
      tests::reader::overview::declarations::retained_history_declaration_survives_lost_reply_but_not_filter_or_readback \
      tests::reader::overview::declarations::retained_history_declaration_does_not_capture_cancelled_signatures \
      tests::reader::overview::retained_history_activity_filters_pending_before_explicit_lookup \
      tests::reader::overview::retained_timeline_orders_both_sites_and_opens_one_exact_decision \
      tests::reader::overview::retained_timeline_pages_offline_then_drops_expired_selection \
      tests::reader::overview::retained_timeline_rechecks_binding_before_selection_and_discards_stale_pages \
      tests::reader::overview::retained_history_activity_rechecks_pairing_lifecycle_and_expiry_offline \
      tests::reader::overview::retained_history_activity_does_not_interrupt_or_restart_inbox_reads \
      tests::reader::overview::retained_history_for_another_mac_survives_removal_of_its_neighbor \
      tests::reader::overview::retained_history_only_queries_the_reselected_mac_after_explicit_choice \
      tests::reader::overview::retained_history_never_extends_deadline_or_survives_lost_pairing \
      confirmation::history::tests::delivery_matches_full_site_and_digest_without_extending_expiry \
      tests::reader::overview::delivery_batch_queries_only_the_reselected_mac \
      tests::reader::delivery::delivery_batch_checks_each_pending_digest_once_and_skips_confirmed \
      tests::reader::delivery::delivery_batch_stops_on_cancel_background_and_timeout_without_replay \
      tests::reader::delivery::delivery_batch_preserves_the_verified_prefix_on_late_second_reply \
      tests::reader::delivery::delivery_batch_never_uses_a_changed_pairing_or_credits_its_reply \
      tests::reader::delivery::delivery_batch_shows_stop_warning_and_does_not_hide_it_behind_totals \
      tests::reader::delivery::delivery_batch_does_not_query_an_expired_second_entry_or_replace_it \
      tests::reader::delivery::delivery_expiry_does_not_substitute_another_record_under_the_filter \
      tests::reader::delivery::delivery_failed_refresh_preserves_prior_evidence_without_claiming_live_authority \
      tests::reader::delivery::delivery_filter_never_credits_an_approval_from_a_revoke_with_the_same_id \
      tests::reader::delivery::delivery_needs_verified_readback_and_late_tracking_cannot_mark_received \
      tests::reader::delivery::delivery_rechecks_pairing_after_signing_and_after_the_reply \
      tests::reader::history_recovers_an_earlier_ambiguous_decision_after_a_newer_denial \
      tests::reader::history_separates_approval_and_revocation_for_the_same_network_task \
      tests::reader::old_screen_cannot_approve_clarified_reason_and_refresh_shows_new_scope; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  echo 'Verified recent decision history, expiry, signature cancellation and scoped encrypted readback.'
  for check in restart_receipt_is_scoped_fresh_and_keeps_counts_across_revoke_and_finish \
      restart_receipt_distinguishes_reservation_failure_unknown_result_and_missing_audit \
      sites::tests::restart_receipt_requires_matching_mode_counts_and_original_decision \
      tests::reader::encrypted_restart_receipt_after_finish_counts_one_replayed_step; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  for check in network_evidence_is_domain_separated_bounded_and_read_only \
      phone_baseline_is_fresh_scoped_rate_limited_and_never_restores \
      local_network_recovery_requires_matching_history_and_current_baseline \
      recovery_check::tests::recovery_mcp_accepts_only_an_exact_round_and_filters_peer_failures \
      recovery_check::tests::recovery_pipe_is_bounded_private_and_never_drops_a_partial_round \
      recovery_check::tests::round_recovery_rejects_downgrades_and_does_not_print_the_pin \
      local_recovery_round_matches_only_the_last_activation_even_after_disconnect \
      recovery_check::tests::recovery_requires_exact_binding_and_positive_evidence \
      network_readback_tracks_wake_expiry_disconnect_and_missing_restore_log \
      recovery_retry_updates_only_its_own_decisions_even_after_disconnect \
      sites::tests::network_receipt_requires_matching_mode_attempt_and_decision \
      tests::reader::encrypted_screen_confirms_simulated_recovery_after_lost_reply_and_disconnect \
      tests::phone_approves_limited_vpn_rounds_and_revokes_between_them; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  echo 'Verified request-specific network recovery and encrypted phone readback.'
  for check in recovery_tracking_follows_rounds_until_disconnect_without_resubmitting \
      recovery_tracking_after_timeout_stops_offline_and_requires_a_new_tap \
      recovery_tracking_drops_a_late_receipt_on_timeout_refresh_or_background \
      recovery_tracking_honors_read_limit_and_stops_on_revoked_pairing; do
    grep -Fxq "test tests::reader::$check ... ok" "$work/tests.log"
  done
  echo 'Verified bounded foreground recovery tracking, interruption and no repeat decisions.'
  # BEGIN installation inspection. Only run the CLI built from source here.
  (
    umask 077
    app="$work/mock/DevKey.app"
    export DEVKEY_HOME="$work/check-home"
    mkdir -p "$DEVKEY_HOME" "$app"/Contents/{Helpers,MacOS,Resources,Library/LaunchAgents,_CodeSignature}
    bin="$app/Contents/Helpers/devkey"
    cp "$CARGO_TARGET_DIR/debug/devkey" "$bin"
    for file in MacOS/DevKey Info.plist Resources/LICENSE _CodeSignature/CodeResources \
        Library/LaunchAgents/dev.devkey.preview.plist Library/LaunchAgents/dev.devkey.preview-bridge.plist; do
      printf 'fixture\n' > "$app/Contents/$file"
    done
    chmod 700 "$app/Contents/MacOS/DevKey"
    printf 'synthetic-private\n' > "$DEVKEY_HOME/config.json"
    "$bin" check-install | jq -e '. == {"metadataOnly":true,"preview":true,"systemJobs":false,
      "networkPolicy":false,"recoveryRecord":false}' >/dev/null
    ln -s missing "$DEVKEY_HOME/pending-network.json"
    printf '[]' > "$DEVKEY_HOME/network.json"
    "$bin" check-install | jq -e '.networkPolicy and .recoveryRecord' >/dev/null
    chmod 0666 "$DEVKEY_HOME/network.json"
    if "$bin" check-install >"$work/out" 2>"$work/err"; then
      exit 1
    fi
    test ! -s "$work/out"
    grep -Fq 'network.json' "$work/err"
    test "$(readlink "$DEVKEY_HOME/pending-network.json")" = missing
    test "$(find "$DEVKEY_HOME" -mindepth 1 | wc -l)" -eq 3
    printf 'synthetic-private\n' | cmp - "$DEVKEY_HOME/config.json"
    printf '[]' | cmp - "$DEVKEY_HOME/network.json"
    echo 'Verified read-only installation metadata and recovery warnings.'
  )
  # END installation inspection.
  for check in install_tests::network_policy_refuses_unsafe_files_in_inspection_and_service \
      install_tests::offline_inspection_never_parses_private_data_or_clears_recovery \
      install_tests::package_inspection_requires_complete_matching_jobs_and_owned_unlinked_files \
      services::maintenance::tests::only_closed_preview_verification_tasks_allow_teardown; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  python3 -I .github/kit/check-policy.py
  cargo build --locked --manifest-path deploy/catalog/Cargo.toml
  python3 -I .github/kit/check-catalog.py
  cargo build --locked --offline --manifest-path deploy/pools/Cargo.toml
  python3 -I .github/kit/check-registry.py
  (cd "$kit"; bash source/checks/rebuild-edge-kit.sh "$work/independent")
  # Execute only locally rebuilt Workers. Never execute scripts from component ZIPs.
  (cd "$kit"; bash source/checks/rebuild-accounts-kit.sh "$work/accounts-rebuild" "$CARGO_TARGET_DIR/debug/devkey-review")
  account_worker="$work/accounts-rebuild/cloud"
  (
    # Run only the independent rebuild, with temporary HOME, synthetic keys and local D1.
    cargo build --locked --offline --manifest-path cloud/Cargo.toml --example local-proof
    npm install --prefix "$work/site-tools" --no-audit --no-fund wrangler@4.173.1
    rebuilt="$work/accounts-rebuild/out/DevKey-accounts.zip"
    revision=$(awk '$1=="DevKey-accounts.zip"{print $2}' "$kit/BUILDS")
    PATH="$work/site-tools/node_modules/.bin:$PATH" python3 -I checks/site-drill.py "$CARGO_TARGET_DIR/debug" \
      "$revision" "$(sha256sum < "$rebuilt" | cut -d' ' -f1)" "$rebuilt"
    export NODE_PATH="${NODE_PATH:-$RUNNER_TEMP/worker-tools/node_modules}"
    for check in paid_routes_pin_provider_path_secret_and_token_field \
        compatible_stream_hides_reasoning_and_allows_one_usage_trailer_after_finish \
        tests::only_exact_single_target_grants_are_sent \
        tests::interrupted_streams_and_credential_echoes_never_release_text; do
      grep -Fxq "test $check ... ok" "$work/tests.log"
    done
    (cd "$work/independent/edge"; node "$kit/source/edge/check.cjs" --federated) | tee "$work/federated.log"
    grep -Fxq 'Verified 110 federated catalog binding requests with synthetic signatures and revocations.' "$work/federated.log"
    (cd "$work/independent/edge"; node "$kit/source/edge/check-asc.cjs") | tee "$work/asc.log"
    grep -Fxq 'Verified 56 isolated App Store Connect requests and 18 scoped Apple JWTs.' "$work/asc.log"
    (cd "$work/independent/edge"; node "$kit/source/edge/check-asc-phone.cjs") | tee "$work/asc-phone.log"
    grep -Fxq 'Verified 60 isolated App Store Connect phone requests with P-256 and D1.' "$work/asc-phone.log"
    node deploy/stream/check-asc.cjs "$work/independent/edge" | tee "$work/asc-client.log"
    grep -Fxq 'Verified 10 Rust ASC issuer and client cases with 6 isolated Apple lookups.' "$work/asc-client.log"
    node deploy/stream/check.cjs "$work/independent/edge" | tee "$work/stream-client.log"
    grep -Fxq 'Verified 40 Rust stream client cases with five isolated gateway targets and 25 simulated forwards.' "$work/stream-client.log"
    cp edge/account-ticket.sql "$work/independent/edge/"
    cp -R edge/pool-migrations "$work/independent/edge/"
    (cd "$work/independent/edge"; node "$kit/source/edge/check-live.cjs") | tee "$work/live-status.log"
    grep -Fxq 'Verified 156 live account pool requests, 216 private checks and 44 single forwards.' "$work/live-status.log"
    (cd "$work/independent/edge"; node "$kit/source/edge/check-live.cjs" --providers) | tee "$work/provider-status.log"
    grep -Fxq 'Verified 630 live account pool requests, 812 private checks and 182 single forwards.' "$work/provider-status.log"
    for check in live::tests::live_bindings_are_test_only_and_site_specific \
        live::tests::live_registration_binds_both_site_keys_and_rejects_inconsistent_rows \
        live::tests::live_checks_require_exact_signed_scope_deadline_and_fresh_challenge; do
      grep -Fxq "test $check ... ok" "$work/tests.log"
    done
    for test in request_cli_checks_scope_and_revocations route_exceptions_require_the_matching_issuer_and_never_override_revocation malformed_configuration_and_ambiguous_request_paths_are_refused; do
      grep -Fxq "test requests::$test ... ok" "$work/tests.log"
    done
    node deploy/admin/check-logout.cjs "$account_worker" | tee "$work/account-logout.log"
    grep -Fxq 'Verified reviewed batch approval, selective cancellation and registration consumption in local D1.' "$work/account-logout.log"
    grep -Fxq 'Verified scoped paid text disable with shared client, sibling device and retained session in local D1.' "$work/account-logout.log"
    grep -Fxq 'Verified account-scoped device review, pinned revocation and six signed client checks with local D1.' "$work/account-logout.log"
    grep -Fxq 'Verified admin logout with local D1, rejected old sessions and proofs, preserved other user and fresh login.' "$work/account-logout.log"
    grep -Fxq 'Verified single account state, scoped revocation and rejection of a mismatched site key.' "$work/account-logout.log"
    node deploy/admin/check-https.cjs "$account_worker" | tee "$work/account-https.log"
    grep -Fxq 'Verified two and eight account routes over local TLS, untrusted CA and blocked registration.' "$work/account-https.log"
    node cloud/check-history-cleanup.cjs "$account_worker" | tee "$work/history-cleanup.log"
    grep -Fxq 'Verified scheduled decision history cleanup, batch limits, schema drift and independent paid expiry in local D1.' "$work/history-cleanup.log"
    node cloud/check-grants.cjs "$account_worker" "$work/independent/edge" | tee "$work/grants.log"
    for policy in closed approved open; do
      grep -Fxq "Verified read-only registration checks with policy $policy." "$work/grants.log"
    done
    grep -Fxq 'Verified opt-in decision history, two isolated queues, bounded paging and cleanup in local D1.' "$work/grants.log"
    grep -Fxq 'test grants::history::tests::history_pages_bind_origin_session_queue_nonce_and_order ... ok' "$work/tests.log"
    grep -Fxq 'test grants::summary::tests::counts_require_a_single_nonce_and_an_exact_reply ... ok' "$work/tests.log"
    grep -Fxq 'test grants::summary::tests::page_is_bounded_ordered_and_unambiguous ... ok' "$work/tests.log"
    grep -Fxq 'test grants::summary::tests::paged_reads_bind_direction_and_preserve_legacy_first_page ... ok' "$work/tests.log"
    grep -Fxq 'Verified 19 unclaimed catalog receipt requests.' "$work/grants.log"
    grep -Fxq 'Verified 20 catalog page requests with changing membership.' "$work/grants.log"
    grep -Fxq 'Verified 15 isolated catalog inbox requests.' "$work/grants.log"
    grep -Fxq 'Verified 15 scoped catalog count requests.' "$work/grants.log"
    grep -Fxq 'Verified 123 isolated account and catalog grant requests.' "$work/grants.log"
    cp edge/review-spent.sql "$work/independent/edge/"
    node deploy/grant/check.cjs "$account_worker" "$work/independent/edge" --reviewed | tee "$work/paid-review.log"
    grep -Fxq 'Verified paid QR lookup through Native Shell and both decision paths with local D1.' "$work/paid-review.log"
    grep -Fxq 'Verified short-lived finance handoff with independently pinned owner lookup.' "$work/paid-review.log"
    grep -Fxq 'Verified member consent and private owner signoff with two Native Shell sessions and D1.' "$work/paid-review.log"
    grep -Fxq 'Verified site-wide declaration limits, concurrent independent clients and atomic D1 redemption.' "$work/paid-review.log"
    grep -Fxq 'Verified aggregate cleanup checks, overdue data, missing index and isolated recovery.' "$work/paid-review.log"
    grep -Fxq 'Verified unclaimed paid paging after collection and access changes.' "$work/paid-review.log"
    grep -Fxq 'Verified Native Shell paid receipt recovery and withdrawal with local D1.' "$work/paid-review.log"
    grep -Fxq 'Verified both paid inbox page boundaries and access revocation.' "$work/paid-review.log"
    grep -Fxq 'Verified paid inbox metadata isolation before full review.' "$work/paid-review.log"
    grep -Fxq 'Verified signed paid declaration and provider payload isolation.' "$work/paid-review.log"
    grep -Fxq 'Verified scoped paid counts without opening review details.' "$work/paid-review.log"
    grep -Fxq 'Verified encrypted D1 review and rejection of plaintext, tampered and swapped rows.' "$work/paid-review.log"
    grep -Fxq 'Verified live D1 revocation after the first gateway stream chunk.' "$work/paid-review.log"
    for scenario in openai off no-cleanup; do
      grep -Fxq "Verified expiry sweep: $scenario" "$work/paid-review.log"
    done
    for scenario in openai xai deepseek openrouter ark race deny off no-access disable logout expired in-flight truncated revoked device account retire wrong-key no-store reused-key no-cleanup withdraw withdraw-race \
        live-openai live-openrouter live-xai live-deepseek live-ark live-empty live-missing live-paused live-block \
        live-pause-flight live-block-flight live-version-flight live-wrong-model live-dual live-typo live-future live-midstream \
        scoped-{,live-}{openai,xai,deepseek,openrouter,ark,legacy-issuer,legacy-edge} scoped-revoked scoped-live-midstream scoped-disable \
        budget-{downgrade,xai,deny,withdraw,logout,truncated,revoked} \
        finance-{xai,deny,withdraw,logout,retire,device,expired,in-flight}; do
      grep -Fxq "Verified one-shot review: $scenario" "$work/paid-review.log"
    done
    node deploy/grant/check.cjs "$account_worker" "$work/independent/edge" --cosign | tee "$work/catalog-cosign.log"
    grep -Fxq 'Verified owner departure invalidates endorsed pending and collected grants after reassignment.' "$work/catalog-cosign.log"
    grep -Fxq 'Verified Native Shell owner endorsement, separate member approval and live revocation by either account.' "$work/catalog-cosign.log"
    node deploy/grant/check.cjs "$account_worker" "$work/independent/edge" --enrollment | tee "$work/catalog-join.log"
    grep -Fxq 'Verified atomic team departure across four devices, roster drift and unrelated owner preservation.' "$work/catalog-join.log"
    grep -Fxq 'Verified Native Shell and Rust live grant case: team' "$work/catalog-join.log"
    grep -Fxq 'Verified team roster swaps and refusal of writes with a replaced D1 removal trigger.' "$work/catalog-join.log"
    grep -Fxq 'Verified scoped team removal before approval, before collection and at live gateway use.' "$work/catalog-join.log"
    grep -Fxq 'Verified separate iPhone paid permission disable, signed scope and independent D1 readback.' "$work/catalog-join.log"
    grep -Fxq 'Verified account-wide iPhone client management without invitations and isolated signed revocation.' "$work/catalog-join.log"
    grep -Fxq 'Verified Native Shell and Rust live grant case: invite' "$work/catalog-join.log"
    grep -Fxq 'Verified pinned client before and after revocation: invite' "$work/catalog-join.log"
    grep -Fxq 'Verified pinned client before and after revocation: phone-invite' "$work/catalog-join.log"
    grep -Fxq 'Verified Native Shell and Rust live grant case: phone-invite' "$work/catalog-join.log"
    grep -Fxq 'Verified invitation isolation, expiry, cancellation, disabled accounts, concurrent redemption and revocation.' "$work/catalog-join.log"
    grep -Fxq 'Verified invitation count isolation, signed review and atomic refusal after a device change.' "$work/catalog-join.log"
    grep -Fxq 'Verified a fresh signed review can issue and cancel with four unchanged devices.' "$work/catalog-join.log"
    grep -Fxq 'Verified refusal after an equal-count device swap without issuing a new invitation.' "$work/catalog-join.log"
    grep -Fxq 'Verified local fingerprint filtering across invitation pages before revocation.' "$work/catalog-join.log"
    grep -Fxq 'Verified paged device history, tied timestamps, account and route isolation and older device revocation.' "$work/catalog-join.log"
    node deploy/grant/check.cjs "$account_worker" "$work/independent/edge" --window | tee "$work/window.log"
    grep -Fxq 'Verified four HTTP window checks across sessions without spending or refreshing the budget.' "$work/window.log"
    grep -Fxq 'Verified signed MCP device check with both packaged Workers.' "$work/window.log"
    grep -Fxq 'Verified snapshot-bound window and quota checks before spending.' "$work/window.log"
    grep -Fxq 'Verified one MCP window read, another connection refused and no replay.' "$work/window.log"
    grep -Fxq 'Verified Native Shell and Rust live grant case: window' "$work/window.log"
    grep -Fxq 'Verified CLI fingerprint and local invitation selection before window approval.' "$work/window.log"
    grep -Fxq 'Verified pinned MCP window status, cooldown and stop without spending.' "$work/window.log"
    grep -Fxq 'Verified unclaimed window visibility, session isolation and unchanged budget.' "$work/window.log"
    grep -Fxq 'Verified signed early stop and retirement of the live catalog ticket.' "$work/window.log"
    node deploy/grant/check.cjs "$account_worker" "$work/independent/edge" --codex-link | tee "$work/catalog-link.log"
    grep -Fxq 'Verified Codex offline receipt match and separate pending and approved checks without pickup.' "$work/catalog-link.log"
    grep -Fxq 'Verified private catalog link from Codex through a signed phone decision.' "$work/catalog-link.log"
    node deploy/grant/check.cjs "$account_worker" "$work/independent/edge" --recovery | tee "$work/catalog-recovery.log"
    grep -Fxq 'Verified pinned gateway-only MCP against packaged Worker.' "$work/catalog-recovery.log"
    for scenario in mcp-http mcp-read mcp-denied; do
      grep -Fxq "Verified session-bound catalog link through phone decision: recover-$scenario" "$work/catalog-recovery.log"
    done
    for scenario in normal ack pending token read deny mcp-http mcp-oauth mcp-wag mcp-read mcp-denied mcp-withdraw mcp-lost mcp-drop mcp-swap; do
      grep -Fxq "Verified isolated catalog recovery: recover-$scenario" "$work/catalog-recovery.log"
    done
    node deploy/grant/check.cjs "$account_worker" "$work/independent/edge" --live | tee "$work/live-client.log"
    grep -Fxq 'Verified Native Shell recovery and confirmed withdrawal with local D1.' "$work/live-client.log"
    for scenario in ticket sessions deny withdraw logout device account in-flight provider-anthropic provider-xai provider-deepseek provider-openrouter provider-gemini provider-elevenlabs provider-ark provider-fish; do
      grep -Fxq "Verified Native Shell and Rust live grant case: $scenario" "$work/live-client.log"
    done
    node deploy/grant/check.cjs "$account_worker" "$work/independent/edge" | tee "$work/grant-client.log"
    grep -Fxq 'Verified Rust client, matching phone code, pending poll, signed decision and exactly one isolated gateway read.' "$work/grant-client.log"
  )
  for check in cooldown::tests::cooldown_never_shortens_and_is_bounded pool_verdict_status_and_quota_boundaries \
      pool_verdict_retry_dates_and_precedence pool_cooldown_separates_slot_scope_and_revision \
      registry_cli_pins_policy_and_emits_only_checked_sql registry_scope_separates_deployments_and_authorities \
      registry_head_binds_signed_time_digest_and_restore_floor pool_catalog_requires_trusted_route_and_exact_envelope pool_catalog_restricts_every_binding_even_if_paused \
      pool_catalog_checks_paid_and_utc_cutover pool_cli_pin_covers_exact_bytes_and_reserved_slots \
      pool_signature_origin_and_freshness pool_order_and_redaction \
      pool_rejects_ambiguous_or_cross_origin_configuration pool_cli_verifies_without_reading_secret_bindings \
      realtime_one_text_request_only realtime_response_order_and_identity \
      realtime_no_cross_frame_credentials realtime_frame_limits \
      one_pinned_prompt_and_cost_bound all_utf8_and_frame_boundaries_preserve_text \
      split_credentials_are_withheld_before_release no_success_on_bad_or_truncated_sse \
      catalog::tests::phone_gateway_cannot_downgrade_or_extend_a_read \
      catalog::tests::cloud_posts_only_one_signature_and_rejects_swapped_responses \
      tests::cloud_catalog_phone_signs_only_the_reviewed_gateway_and_deadline \
      tests::phone_catalog_mac_approval_and_optional_worker; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  for check in private_transfer_matches_review_and_never_installs_in_user_mode \
      first_install::tests::transfer_rejects_invalid_uid_hash_framing_and_preview_placeholders \
      first_install::tests::first_install_is_confirmed_private_and_preserves_existing_state \
      first_install::tests::first_install_rejects_links_unsafe_parent_and_last_moment_conflicts \
      first_install::tests::concurrent_first_install_publishes_one_complete_pair \
      network_update::tests::network_update_adds_replaces_and_restores_absence_without_changing_identity \
      network_update::tests::maintenance_system_pin_detects_history_substitution_and_network_drift \
      network_update::tests::network_update_rejects_cancellation_stale_review_busy_service_and_identity_drift \
      network_update::tests::network_update_never_creates_a_lock_or_replaces_an_unsafe_policy \
      network_update::tests::network_update_rechecks_under_lock_after_confirmation_before_any_commit \
      network_update::tests::network_update_rejects_an_inherited_busy_lock_before_confirmation \
      network_update_cli_shows_exact_delta_and_rejects_user_installation \
      script_review_compares_only_pinned_targets_and_separates_restoration \
      script_review_redacts_prompts_and_never_runs_input_or_guesses_dynamic_targets \
      script_review_fails_closed_on_invalid_policy_and_bounded_input \
      first_install::handoff::tests::handoff_refuses_changed_package_links_and_unsafe_directories \
      first_install::handoff::tests::offline_comparison_never_probes_other_users_or_unreviewed_targets \
      handoff::tests::review_requires_bound_reports_and_exact_network_outcomes \
      handoff::tests::review_picker_separates_live_check_and_clears_on_edit_or_cancel \
      first_install::prepare::tests::form_creates_private_verified_pair_without_overwriting \
      first_install::prepare::tests::invalid_or_changed_form_never_publishes_partial_files \
      prepare::tests::network_form_binds_the_exact_phone_project_and_selected_services \
      prepare::tests::network_form_requires_current_review_and_cancels_before_generation \
      network::draft::tests::only_selected_getters_supply_the_exact_five_baselines \
      network::draft::tests::invalid_selections_never_start_a_read \
      network::draft::tests::active_unknown_or_malformed_baselines_never_produce_partial_targets \
      policy_network::tests::draft_creates_one_reviewable_private_file_and_rejects_stage_drift \
      draft_network_cli_refuses_unavailable_targets_and_existing_policies \
      policy_review_matches_system_discovery_without_recovery_or_installation \
      policy_review_rejects_unsafe_files_and_never_processes_pending_recovery \
      policy_review_rejects_wrong_user_service_phone_and_malformed_targets; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  for check in interrupted_network_recovery \
      round_restore_never_rearms_after_external_cleanup_or_lost_marker \
      observed_baseline_prevents_disabling_a_later_external_activation \
      observed_baseline_survives_marker_failure_before_cleanup_and_repair \
      failed_marker_validation_blocks_undo_even_after_permission_repair \
      uncertain_undo_never_replays_and_local_marker_status_is_rechecked \
      undo_rechecks_the_live_target_and_marker_before_the_command \
      recovery::tests::verification_marker_requires_current_scope_and_never_claims_success \
      successful_undo_cannot_repeat_after_a_lost_readback \
      recovery::tests::verification_only_requires_a_valid_local_recovery \
      activation_cannot_report_success_when_its_recovery_record_is_lost \
      retry_after_aborted_preparation_clears_only_the_record \
      startup_check::tests::startup_history_is_independent_of_current_recovery_and_never_confirms_a_task \
      startup_check::tests::baseline_requires_a_fresh_consistent_read_and_the_bound_mode \
      startup_readback_is_target_bound_and_distinct_from_history \
      failed_startup_undo_keeps_the_service_stopped_until_inspection \
      install_tests::startup_audit_failure_is_reported_without_restoring_twice \
      recovery::tests::startup_note_is_historical_and_separate_from_current_recovery \
      recovery::tests::startup_note_rejects_unknown_or_mixed_mode_reports \
      tasks::tests::local_revoke_requires_confirmation_and_shows_simulated_recovery; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  echo 'Verified interrupted recovery, repeated crashes and historical desktop notes.'
  # A simulated interrupted test must be recovered even if the new service
  # rejects the policy. Use disposable public keys and an isolated preview.
  (
    umask 077
    public_key() {
      openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 |
        openssl pkey -pubout -outform DER | tail -c 65 | base64 -w 0
    }
    reader=$(public_key)
    approver=$(public_key)
    bin="$work/mock/DevKey.app/Contents/Helpers/devkey"
    python3 -I .github/kit/check-codex.py "$bin" "$reader.$approver"
    python3 -I .github/kit/check-startup.py "$bin" "$reader.$approver"
    for case_name in writable hardlink fifo oversized symlink; do
      export DEVKEY_HOME="$work/upgrade-$case_name"
      "$bin" init Example "$reader.$approver" >/dev/null
      journal="$DEVKEY_HOME/pending-network.json"
      policy="$DEVKEY_HOME/network.json"
      jq -ce '.[] | select(.kind=="vpn")' devkey/macos/network.example.json > "$journal"
      case "$case_name" in
        writable) printf '[]' > "$policy"; chmod 0666 "$policy" ;;
        hardlink) printf '[]' > "$policy"; ln "$policy" "$DEVKEY_HOME/alias" ;;
        fifo) mkfifo "$policy" ;;
        oversized) printf '%16383s[]' '' > "$policy" ;;
        symlink) ln -s missing "$policy" ;;
      esac
      if timeout 10 "$bin" serve >"$work/out" 2>"$work/err"; then
        exit 1
      else
        test "$?" -eq 1
      fi
      test ! -e "$journal"
      test ! -e "$DEVKEY_HOME/control.sock"
      jq -se 'length == 1 and .[0].event == "network_baseline_confirmed"' "$DEVKEY_HOME/audit.jsonl" >/dev/null
    done
    echo 'Verified simulated VPN recovery precedes rejection of five unsafe policy layouts.'
  )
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
  grep -Fxq 'test binding::reviewed_tests::reviewed_binding_requires_exact_startup_bytes_and_idle_system_authority ... ok' "$work/tests.log"
  grep -Fxq 'test git_exposure_matches_real_tracked_ignored_and_visible_files_without_paths ... ok' "$work/tests.log"
  grep -Fxq 'test git_inventory_rejects_truncation_ambiguity_and_unreported_files ... ok' "$work/tests.log"
  python3 -I checks/git-exposure.py "$CARGO_TARGET_DIR/debug/devkey"
  for check in git_draft_targets_keep_workflow_and_worker_sources_separate_and_feed_vault_review \
      git_draft_targets_reject_ambiguous_mappings_and_wrong_environments \
      git_draft_github_source_keeps_environment_jobs_out_of_repository_mappings \
      git_draft_github_source_refuses_retargeting_and_unreviewed_names \
      github_source_scopes_audit_status_and_rotation_with_stable_positions \
      git_draft_named_workers_match_exact_files_and_keep_manual_aliases \
      git_draft_named_workers_never_fall_back_or_publish_a_partial_match \
      git_draft_worker_subprojects_need_their_own_config_and_exact_file \
      git_draft_worker_subprojects_reject_ambiguous_services_and_shared_sources \
      worker_environment_pins_scope_review_status_and_rotation \
      git_draft_worker_identity_uses_effective_account_and_never_retargets \
      worker_pin_comparison_is_offline_explicit_and_redacted \
      git_draft_origin_is_bounded_credential_free_and_never_disclosed; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  python3 -I checks/worker-environments.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/shipkey-project.py "$CARGO_TARGET_DIR/debug/devkey"
  for check in onepassword_references_match_shipkey_and_never_read_environment_files \
      bitwarden_preserves_item_and_custom_field_identity_with_no_inline_secret \
      vault_rejects_ambiguous_placements_unsafe_names_links_and_drafts \
      status_redacts_identity_and_never_confuses_backends_or_locked_states; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  for check in project_status_follows_aliases_and_attributes_vault_and_destination_gaps_separately \
      project_status_distinguishes_unknown_from_empty_on_both_sides \
      project_status_rejects_bad_scope_unexpected_fields_and_ambiguous_names_without_output; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  python3 -I checks/project-status.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/vault.py "$CARGO_TARGET_DIR/debug/devkey"
  for check in scanner_accepts_spaced_vault_and_item_titles_from_private_selection \
      pull_refresh_replaces_only_the_prior_assignment_and_binds_both_mappings \
      pull_update_resumes_or_reverses_a_verified_partial_pair \
      pull_update_dev_vars_verifies_every_interruption_and_reverses_in_order \
      pull_update_dev_vars_requires_an_existing_exact_companion_and_explicit_scope \
      pull_update_rejects_drift_and_never_touches_custom_files \
      pull_update_refuses_unsealed_recovery_replacement_and_reverse_order \
      pull_update_distinguishes_selected_from_changed_positions \
      pull_refresh_envrc_only_exchanges_the_exact_old_script_after_primary_review \
      pull_refresh_envrc_rejects_implicit_modes_extra_exports_and_unsafe_files \
      pull_explicit_fields_preserve_local_values_and_bind_recovery_to_the_selection \
      pull_explicit_fields_companion_requires_selected_primary_and_independent_undo \
      pull_template_merge_preserves_unselected_values_and_binds_undo \
      pull_template_merge_rejects_stale_plans_and_equivalent_recovery_substitution \
      pull_template_companion_checks_only_selected_references_and_has_separate_undo \
      pull_merge_preserves_local_bytes_and_restores_the_original_inode \
      pull_merge_refuses_drift_and_partial_recovery_without_overwriting_edits \
      pull_merge_rejects_conflicts_unsafe_files_and_unreviewed_placements \
      pull_refs_pins_shipkey_target_and_writes_only_complete_private_references \
      pull_refs_rejects_extra_missing_or_misplaced_names_and_unsafe_files \
      inventory_all_isolates_projects_and_reports_in_requested_order \
      inventory_all_validates_unselected_rows_and_requires_unambiguous_scope \
      inventory_all_rejects_truncation_duplicates_and_excessive_input \
      inventory_matches_exact_shipkey_scope_and_refuses_ambiguous_items \
      inspect_reports_only_positions_and_flags_cross_environment_references \
      selection_limits_both_backends_to_reviewed_blank_template_and_preserves_originals \
      selection_refuses_unreviewed_fields_values_and_links \
      shipkey_list_requires_complete_groups_scope_and_explicit_text_mode; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  python3 -I checks/vault-selection.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/pull-set.py "$CARGO_TARGET_DIR/debug/devkey"
  for check in rotation_resumes_partial_alias_updates_and_requires_test_before_retirement \
      rotation_cloudflare_distinguishes_immediate_invalidation_and_manual_override \
      rotation_rejects_mixed_scopes_unsafe_journals_and_configuration_drift \
      rotation_archives_only_completed_receipts_and_never_replays_an_old_run \
      rotation_concurrent_progress_never_accepts_the_same_receipt_twice; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  python3 -I checks/rotation.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/op-terminal.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/bw-list.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/ledger-status.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/reference.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/push.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/plugin-cleanup.py
  python3 -I checks/codex-plugin.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/codex-doctor.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/bridge-check.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/private-bridge.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/network-update.py "$CARGO_TARGET_DIR/debug/devkey"
  python3 -I checks/sync-selection.py "$CARGO_TARGET_DIR/debug/devkey"
  for check in multi_field_item_edits_require_a_local_terminal_without_disclosing_input \
      scan::project::vault::op::client::process_tests::multiple_fields_process_preserves_other_sections_and_refuses_uncertain_results \
      scan::project::vault::op::replace::tests::multiple_fields_requires_exact_declared_sections_and_provider_assignments \
      scan::project::vault::op::replace::tests::multiple_fields_keeps_add_and_update_separate_and_requires_fresh_consent \
      scan::project::vault::op::replace::tests::multiple_fields_new_reference_must_match_exact_target_and_peers_must_survive; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  for check in reference_plan_is_private_scope_bound_and_never_invokes_a_vault \
      scan::project::vault::reference::tests::reference_batch_matches_all_seven_shipkey_groups_with_quoted_values \
      scan::project::vault::reference::tests::reference_preserves_all_other_bytes_and_borrows_only_the_literal \
      scan::project::vault::reference::tests::reference_rejects_ambiguous_literals_references_and_duplicate_keys \
      scan::project::vault::op::replace::migration::checks::many_tests::op_reference_many_reversible_single_exchange_and_bound_order \
      scan::project::vault::op::replace::migration::checks::many_tests::op_reference_many_no_partial_result_on_drift_or_invalid_scope \
      scan::project::vault::op::replace::migration::checks::many_tests::op_reference_many_mixed_field_counts_follow_group_order \
      scan::project::vault::op::replace::migration::checks::op_reference_batch_one_exchange_rechecks_all_fields_and_binds_undo_order \
      scan::project::vault::op::replace::migration::checks::op_reference_batch_rejects_partial_matches_extras_stale_or_wrong_consent \
      scan::project::vault::op::replace::migration::checks::op_reference_exact_swap_and_undo_preserve_original_inode_without_vault_writes \
      scan::project::vault::op::replace::migration::checks::op_reference_refuses_stale_item_mismatched_secret_and_cancelled_confirmations \
      scan::project::vault::op::replace::migration::checks::op_reference_refuses_changes_during_confirmation_and_after_migration \
      scan::project::vault::op::replace::migration::checks::op_reference_rejects_unsafe_paths_busy_lock_existing_output_and_linked_input; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  for check in push_aliases_also_work_in_reference_inspection_and_template_selection \
      push_conflicting_values_references_and_unconfigured_rows_block_staging \
      push_plan_prioritizes_environment_files_and_never_opens_excluded_sources \
      push_rejects_unsafe_inputs_ambiguous_files_and_linked_output \
      push_stages_private_mappings_without_literals_comments_or_source_changes; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  for check in rotation_alias_layout_counts_names_and_rejects_unsupported_automatic_links \
      scan::project::vault::destination::ledger::peer::ledger_peer_snapshot_rechecks_contents_permissions_and_file_identity \
      ledger_peer_reports_coverage_without_crossing_project_or_environment \
      ledger_peer_timestamps_never_override_fingerprint_differences \
      ledger_peer_independent_salts_require_separate_local_comparisons \
      ledger_peer_refuses_aliases_duplicate_flags_and_untrusted_second_input \
      sync_run_rejects_noninteractive_workflows_without_writing_records \
      scan::project::vault::op::replace::batch::tests::sync_run_worker_chain_requires_the_same_script_and_distinct_bindings \
      scan::project::vault::op::replace::batch::tests::sync_run_worker_chain_rejects_split_preflight_drift_and_replay \
      scan::project::vault::op::replace::batch::tests::rotation::sync_run_rotation_checks_all_worker_receipts_against_the_last_deployment \
      scan::project::vault::op::replace::worker::tests::sync_run_worker_create_then_replace_preserves_preceding_binding \
      scan::project::vault::op::replace::batch::tests::single::sync_run_direct_record_round_trips_arguments_and_rejects_checks \
      scan::project::vault::op::replace::batch::tests::single::sync_run_direct_record_is_private_reviewable_and_blocks_repeat_sends \
      scan::project::vault::op::replace::batch::tests::single::sync_run_direct_uncertainty_survives_crashes_and_conflicts_stop_before_submit \
      scan::project::vault::op::replace::batch::tests::single::sync_run_single_requires_explicit_opt_in_and_exactly_one_destination \
      scan::project::vault::op::replace::batch::tests::single::sync_run_single_archives_and_reviews_both_destinations_without_replay \
      scan::project::vault::op::replace::batch::tests::single::sync_run_single_lost_and_interrupted_submissions_stay_uncertain \
      scan::project::vault::op::replace::batch::tests::single::sync_run_single_rejects_legacy_versions_and_incomplete_receipts \
      scan::project::vault::op::replace::batch::tests::rotation::sync_run_single_rotation_requires_full_coverage_and_current_receipt \
      scan::project::vault::op::replace::batch::tests::sync_run_requires_distinct_explicit_destinations_for_one_source \
      scan::project::vault::op::replace::batch::tests::sync_run_resumes_only_the_next_target_and_archives_without_replacement \
      scan::project::vault::op::replace::batch::tests::sync_run_crashes_and_lost_replies_require_deliberate_abandonment \
      scan::project::vault::op::replace::batch::tests::sync_run_racing_processes_submit_once_and_reject_record_damage \
      scan::project::vault::op::replace::batch::tests::sync_run_rejects_changed_source_user_version_config_and_project \
      scan::project::vault::op::replace::batch::tests::sync_run_eight_targets_each_once_with_fresh_processes \
      scan::project::vault::op::replace::batch::tests::sync_run_eight_lost_receipt_at_four_stops_the_tail \
      scan::project::vault::op::replace::batch::tests::sync_run_reviews_active_and_archived_targets_without_values_or_mutation \
      scan::project::vault::op::replace::batch::tests::sync_run_review_preserves_uncertainty_and_abandoned_history \
      scan::project::vault::op::replace::batch::tests::sync_run_review_refuses_ambiguous_unsafe_or_altered_records_and_supports_v1 \
      scan::project::vault::op::replace::worker::tests::sync_run_worker_metadata_review_detects_deployment_drift_and_refuses_retagging \
      scan::project::vault::op::replace::github::tests::sync_run_github_metadata_review_checks_owner_timestamp_and_inventory_without_writing \
      scan::project::vault::op::replace::batch::tests::rotation::sync_run_rotation_checks_all_mappings_modes_and_saved_progress \
      scan::project::vault::op::replace::batch::tests::rotation::sync_run_rotation_requires_current_receipts_and_only_advances_targets \
      scan::project::vault::op::replace::batch::tests::rotation::sync_run_rotation_rejects_older_unlinked_archived_and_uncertain_sync \
      scan::project::vault::op::replace::batch::tests::rotation::sync_run_rotation_rechecks_under_lock_and_records_once_across_processes \
      worker_sync_rejects_noninteractive_checks_and_writes \
      scan::project::vault::op::replace::worker::tests::worker_sync_checks_pinned_account_and_tag_before_client_or_receipt \
      scan::project::vault::op::replace::batch::tests::sync_run_rejects_retargeted_pinned_worker_in_a_mixed_plan \
      scan::project::vault::op::replace::worker::tests::worker_sync_rejects_other_environments_before_accessing_any_client \
      scan::project::vault::op::replace::worker::tests::worker_sync_pins_mapping_and_cloud_identity \
      scan::project::vault::op::replace::worker::tests::worker_sync_test_client_requires_an_explicit_loopback_server \
      scan::project::vault::op::replace::worker::tests::worker_sync_checks_then_publishes_only_one_reviewed_binding \
      scan::project::vault::op::replace::worker::tests::worker_sync_refuses_missing_worker_split_draft_collisions_and_state_changes \
      scan::project::vault::op::replace::worker::tests::worker_sync_never_retries_uncertain_publication \
      github_sync_rejects_noninteractive_checks_and_writes \
      scan::project::vault::op::replace::github::tests::github_source_rejects_other_environments_before_accessing_any_client \
      scan::project::vault::op::replace::github::tests::github_sync_requires_bound_repository_mapping_and_pinned_binary \
      scan::project::vault::op::replace::github::tests::github_sync_checks_metadata_and_requires_two_confirmations_for_a_single_write \
      scan::project::vault::op::replace::github::tests::github_sync_refuses_ambiguous_state_drift_and_cancelled_prompts \
      scan::project::vault::op::replace::github::tests::github_sync_lost_reply_or_stale_metadata_is_never_retried \
      op_list_refuses_pipes_and_unrecognized_options_without_project_changes \
      scan::project::vault::op::client::process_tests::op_mixed_process_matches_both_shipkey_orders_and_keeps_staging \
      scan::project::vault::op::replace::batch_push::many::mixed::tests::mixed_preserves_order_skips_matching_edits_and_never_reuses_a_title \
      scan::project::vault::op::replace::batch_push::many::mixed::tests::mixed_recovers_only_the_pending_creation_or_edit_without_replay \
      scan::project::vault::op::replace::batch_push::many::mixed::tests::mixed_bounds_all_groups_and_fields_together \
      scan::project::vault::op::replace::batch_push::many::mixed::tests::mixed_blocks_drift_cancellation_and_ineligible_selections \
      scan::project::vault::op::client::process_tests::op_create_many_process_groups_new_items_and_only_reads_back_tagged_creations \
      scan::project::vault::op::replace::batch_push::create::tests::op_create_many_groups_fields_and_recovers_lost_reply_without_replay \
      scan::project::vault::op::replace::batch_push::create::tests::op_create_many_limits_scope_and_group_size \
      scan::project::vault::op::replace::batch_push::create::tests::op_create_many_refuses_collisions_and_stops_on_partial_completion \
      scan::project::vault::op::client::process_tests::op_push_many_process_preserves_sections_and_verifies_lost_reply \
      scan::project::vault::op::replace::batch_push::many::tests::op_push_many_checks_every_group_before_writing_and_stops_on_drift \
      scan::project::vault::op::replace::batch_push::many::tests::op_push_many_enforces_distinct_groups_and_total_limits \
      scan::project::vault::op::replace::batch_push::many::tests::op_push_many_recovers_only_bound_item_and_resumes_without_replay \
      scan::project::vault::op::client::process_tests::op_push_process_submits_one_template_even_when_the_response_is_lost \
      scan::project::vault::op::replace::batch_push::tests::op_push_preserves_other_contents_and_checks_post_write_version \
      scan::project::vault::op::replace::batch_push::tests::op_push_uncertain_write_can_only_verify_exact_selection_and_layout \
      scan::project::vault::op::replace::batch_push::tests::op_push_refuses_unsafe_inputs_and_cross_item_requests \
      scan::project::vault::op::replace::batch_push::tests::op_push_merges_up_to_eight_changes_and_rejects_overflow \
      scan::project::vault::op::replace::batch_push::tests::op_push_matches_shipkey_combined_fields \
      scan::project::vault::op::client::process_tests::op_ledger_many_process_observes_two_whole_item_passes_without_writes \
      scan::project::vault::op::replace::ledger::tests::op_ledger_many_compares_sixty_positions_across_two_items \
      scan::project::vault::op::replace::ledger::tests::op_ledger_many_requires_each_record_and_rejects_late_changes \
      scan::project::vault::op::replace::ledger::tests::op_ledger_requires_approval_stable_account_item_and_records \
      scan::project::vault::op::replace::ledger::tests::op_ledger_compares_sixty_shipkey_positions_without_exporting_values \
      scan::project::vault::op::client::process_tests::op_ledger_process_reads_only_the_reviewed_item_and_rechecks_other_sections \
      scan::project::vault::bw::ledger::tests::bitwarden_ledger_selects_exact_values_across_notes_and_scopes \
      scan::project::vault::bw::ledger::tests::bitwarden_ledger_rejects_ambiguous_or_unreadable_fields \
      scan::project::vault::bw::edit::batch::many::tests::bitwarden_many_resumes_only_after_exact_recovery \
      scan::project::vault::bw::edit::batch::many::tests::bitwarden_many_preflights_every_note_and_stops_on_late_change \
      scan::project::vault::bw::edit::batch::many::tests::bitwarden_many_binds_distinct_notes_and_limits_fields \
      scan::project::vault::bw::edit::batch::tests::bitwarden_batch_once_preserves_unselected_and_blocks_drift \
      scan::project::vault::bw::edit::batch::tests::bitwarden_batch_recovery_requires_all_values_and_exact_scope \
      scan::project::vault::bw::edit::batch::tests::bitwarden_batch_rejects_ambiguous_sources_and_mixed_scopes \
      scan::project::vault::bw::edit::batch::tests::bitwarden_batch_matches_shipkey_combined \
      scan::project::vault::bw::edit::tests::bitwarden_edit_preserves_notes_order_and_other_environments \
      scan::project::vault::bw::edit::tests::bitwarden_edit_refuses_drift_conflict_and_redaction \
      scan::project::vault::bw::edit::tests::bitwarden_edit_recovery_is_read_only_and_version_bound \
      scan::project::vault::bw::edit::tests::bitwarden_edit_matches_shipkey_merge \
      scan::project::vault::bw::edit::tests::bitwarden_edit_rejects_unsupported_notes \
      scan::project::vault::bw::create::tests::bitwarden_create_matches_shipkey_note_layout \
      scan::project::vault::bw::create::tests::bitwarden_create_fields_submits_once_and_checks_all_values \
      scan::project::vault::bw::create::tests::bitwarden_create_fields_refuses_wrong_scope_conflicts_drift_and_cancellation \
      scan::project::vault::bw::create::tests::bitwarden_create_fields_recovery_binds_source_order_and_receipt_without_replay \
      scan::project::vault::bw::create::tests::bitwarden_create_single_hidden_field_and_receipt \
      scan::project::vault::bw::create::tests::bitwarden_absence_requires_all_states_and_stable_identity \
      scan::project::vault::bw::create::tests::bitwarden_unconfirmed_create_only_rechecks_the_original_receipt \
      scan::project::vault::bw::create::tests::bitwarden_cancel_and_config_drift_stop_before_submission \
      scan::project::vault::bw::create::tests::bitwarden_busy_directory_fails_with_would_block_before_submission \
      scan::project::vault::bw::create::tests::bitwarden_unsafe_receipt_stops_create_and_recovery \
      scan::project::vault::bw::tests::bitwarden_metadata_requires_unique_named_members \
      scan::project::vault::bw::tests::only_current_config_can_start_or_report_a_bitwarden_list \
      scan::project::vault::op::client::process_tests::op_list_process_requests_only_metadata_and_returns_counts \
      scan::project::vault::op::tests::op_list_distinguishes_six_states_and_only_shows_local_titles_on_request \
      scan::project::vault::op::tests::op_list_refuses_drift_bad_scope_and_incomplete_or_inconsistent_lists \
      op_replace_refuses_noninteractive_input_without_reading_a_value \
      scan::project::vault::op::client::process_tests::replacement_process_receives_only_the_reviewed_template_on_stdin \
      scan::project::vault::op::replace::tests::replacement_never_retries_or_reports_success_without_exact_readback \
      scan::project::vault::op::replace::tests::replacement_reads_only_after_consent_and_requires_distinct_matching_values \
      scan::project::vault::op::replace::tests::replacement_rejects_archived_duplicates_identity_changes_and_stale_snapshots \
      scan::project::vault::op::replace::tests::replacement_rejects_extra_content_unknown_types_and_wrong_scope \
      op_commands_refuse_noninteractive_input_and_do_not_touch_the_project \
      scan::project::vault::op::client::process_tests::op_process_receives_one_concealed_field_on_stdin_and_returns_only_metadata \
      scan::project::vault::op::client::tests::fixed_arguments_do_not_inherit_environment_or_pass_secret_values \
      scan::project::vault::op::client::tests::transport_only_accepts_metadata_and_drops_all_create_output \
      scan::project::vault::op::tests::op_creation_is_confirmed_scoped_and_never_retries_an_uncertain_result \
      scan::project::vault::op::tests::op_rejects_invalid_scope_inputs_and_cancellation_without_submission; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  for check in github_target_review_matches_aliases_and_environment_bound_references \
      worker_target_preserves_case_and_array_positions_for_both_backends \
      target_refuses_unknown_sources_duplicate_names_and_wrong_cli_shapes; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  python3 -I checks/destination.py "$CARGO_TARGET_DIR/debug/devkey"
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
  cargo build --locked --offline --manifest-path deploy/tunnel/Cargo.toml
  python3 -I checks/tunnel.py "$CARGO_TARGET_DIR/debug"
  python3 -I checks/pair-terminal.py
  python3 -I checks/tunnel-login.py "$CARGO_TARGET_DIR/debug/devkey"
  DEVKEY_TUNNEL_TEST_HELPER="$CARGO_TARGET_DIR/debug/devkey" \
    cargo test --offline --locked --manifest-path deploy/tunnel/Cargo.toml \
    -- --ignored --exact tests::encrypted_preview_gate_follows_actual_service_and_bridge_state | tee "$work/tunnel.log"
  grep -Fxq 'test tests::encrypted_preview_gate_follows_actual_service_and_bridge_state ... ok' "$work/tunnel.log"
  # Isolated plans use synthetic resource IDs only. Never read credentials,
  # start a tunnel or invoke a Cloudflare API in this job.
  (
    tool="$CARGO_TARGET_DIR/debug/devkey-site"
    plan="$work/private"
    args=(example.org "$plan"
      --preview studio a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2 "/Example User/.cloudflared"
      --system studio b1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2 /Example/.cloudflared
      --preview air c1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2 /Example/.cloudflared
      --accounts staging-worker staging-db d1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2 28170)
    "$tool" prepare "${args[@]}"
    unzip -nq "$kit/DevKey-accounts.zip" -d "$plan/accounts"
    "$tool" check "${args[@]}"
    (cd "$plan/accounts" && sha256sum --check --quiet SHA256SUMS)
    sed -e 's/^name = "devkey-accounts"/name = "staging-worker"/' \
        -e 's/^database_name = "devkey-accounts"/database_name = "staging-db"/' \
        -e 's/REPLACE_WITH_YOUR_D1_ID/d1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2/' \
        -e 's/^namespace_id = "10761"/namespace_id = "28170"/' \
        "$work/site/accounts/wrangler.site.toml" | cmp - "$plan/accounts/wrangler.toml"
    for name in preview-studio preview-air system-studio; do
      port=8791
      prefix=mac
      if [[ "$name" == system-* ]]; then port=8792; prefix=system; fi
      host="devkey-$prefix-${name#*-}.example.org"
      file="$plan/$name/tunnel.yml"
      grep -Fxq "  - hostname: $host" "$file"
      grep -Fxq '    path: ^/devkey/v2$' "$file"
      grep -Fxq "    service: http://127.0.0.1:$port" "$file"
      grep -Fxq '  - service: http_status:404' "$file"
      test "$(grep -c service: "$file")" -eq 2
    done
    custom="$work/explicit-hosts"
    names=(example.org "$custom"
      --preview studio a1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2 /Example/.cloudflared --subdomain mac-test
      --accounts staging-worker staging-db d1f7c798-bbdc-4a71-9a11-d3c2e1b81bd2 28170 --subdomain accounts-test)
    "$tool" prepare "${names[@]}"
    unzip -nq "$kit/DevKey-accounts.zip" -d "$custom/accounts"
    "$tool" check "${names[@]}"
    test "$("$CARGO_TARGET_DIR/debug/devkey-accounts" site-link "${names[@]}")" = \
      'devkey-pair://accounts/v1/accounts-test.example.org'
    sed 's/devkey-accounts.example.org/accounts-test.example.org/g' "$plan/accounts/wrangler.toml" | cmp - "$custom/accounts/wrangler.toml"
    grep -Fxq '  - hostname: mac-test.example.org' "$custom/preview-studio/tunnel.yml"
    grep -Fq 'http.host eq "accounts-test.example.org"' "$custom/edge-rules.txt"
    echo 'Verified site-specific Worker, WAF and bridge names against the archived account service.'
    # A changed port with identical length and permissions must be caught.
    sed -i 's/:8791$/:8792/' "$plan/preview-studio/tunnel.yml"
    if "$tool" check "${args[@]}" >"$work/out" 2>"$work/err"; then
      exit 1
    fi
    test ! -s "$work/out"
    grep -Fq 'changed or unsafe' "$work/err"
    echo 'Verified private deployment plans, three isolated bridges and detection of a swapped port.'
  )
  codex --version
  cargo test --locked --manifest-path devkey/Cargo.toml --test codex -- --ignored --nocapture | tee "$work/codex.log"
  for check in binding::tests::binding_is_typed_and_paths_cannot_add_configuration \
      binding::tests::binding_checks_version_mode_user_and_contract_on_the_connected_peer \
      codex_binding_covers_authority_and_policy_but_never_grants_permission \
      bound_codex_profile_rejects_drift_before_any_request \
      network::companion::tests::every_proxy_checks_only_its_five_companions_and_rejects_drift \
      network::companion::tests::missing_private_or_malformed_settings_never_pass_or_leak \
      network::companion::tests::unrelated_or_changed_targets_do_not_read_proxy_settings \
      checks::preflight_receipt_is_private_and_distinct_from_acceptance \
      checks::only_a_unique_ready_registered_system_target_can_be_inspected \
      distribution::tests::verification_captures_progress_and_rejects_nonzero_exit \
      checks::installed_check_requires_exact_reviewed_bundle_receipt \
      checks::bound_system_acceptance_requires_the_selected_owner_and_mode; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  grep -Fxq 'Codex binding: generated preview profile and checked service before discovery.' "$work/codex.log"
  echo 'Verified Codex binding, stale profiles and explicit legacy mode.'
  for check in binding::check::tests::profile_checks_mode_helper_home_filters_and_wait_time \
      binding::check::tests::profile_rejects_ambiguous_large_or_private_input_without_echo \
      proposals::one_idle_guard_cannot_prompt_twice_across_finish_or_disconnect \
      proposals::every_request_entry_consumes_only_its_own_connection_guard \
      proposals::failed_preflight_and_legacy_proposals_discard_stale_guards \
      proposals::finish_lookup_is_read_only_scoped_and_keeps_audit_failures_visible \
      finished_round_requires_original_connection_and_checks_the_current_baseline \
      finished_round_never_confirms_missing_audit_or_expired_evidence \
      finished_round_after_expiry_refuses_busy_network_and_superseded_task \
      network_preflight_is_target_bound_read_only_and_session_scoped \
      network_preflight_cannot_publish_ready_if_recovery_appears_during_read \
      checks::preflight_mismatch_stops_before_phone_or_cleanup; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  cargo test --locked --offline --manifest-path devkey/Cargo.toml --example devkey-lock-check | tee "$work/lock-tool.log"
  grep -Fxq 'test tests::only_explicit_interactive_observation_by_the_login_user_is_eligible ... ok' "$work/lock-tool.log"
  grep -Fxq 'test locked::owner_check_hides_foreign_and_invalid_consoles ... ok' "$work/lock-tool.log"
  grep -Fxq 'test cycle::tests::three_readings_distinguish_file_states_without_claiming_signing_or_ui_access ... ok' "$work/lock-tool.log"
  grep -Fxq 'test cycle::tests::changed_session_short_lock_relock_and_timeouts_never_return_a_partial_report ... ok' "$work/lock-tool.log"
  grep -Fxq 'test cycle::tests::each_metadata_read_is_bracketed_by_session_file_and_clock_checks ... ok' "$work/lock-tool.log"
  grep -Fxq 'test pause::tests::independent_screen_and_keychain_reports_never_imply_readiness ... ok' "$work/lock-tool.log"
  grep -Fxq 'test pause::tests::wait_needs_initial_lock_and_stable_clear_in_the_same_session ... ok' "$work/lock-tool.log"
  grep -Fxq 'test pause::tests::timeouts_include_os_calls_and_reject_suspension_or_clock_failure ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::calls_bind_the_original_console_and_never_accept_commands ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::screen_only_mode_rejects_both_keychain_tools_and_never_probes_them ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::one_screen_cannot_start_a_wait_for_the_other_mac ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::idle_watch_detects_a_transient_lock_and_latches_session_loss ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::interruption_is_per_connection_and_never_consumes_or_creates_unlock_waits ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::interruption_reports_lock_or_loss_before_next_status_without_rebinding ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::cancelled_interruption_needs_a_fresh_status_and_never_sends_a_late_reply ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::interval::tests::event_wait_honors_both_deadlines_and_coverage_gaps ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::interval::tests::script_watch_reports_once_and_stops_on_the_original_console ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::watch_cannot_reuse_a_previous_lock_or_see_the_other_console ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::interval::tests::expired_or_interrupted_intervals_never_claim_continuity ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::interval::tests::samples_do_not_extend_the_deadline_or_erase_a_lock ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::screen_only_session_loss_during_wait_requires_a_new_connection ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::signing_wait_is_scoped_bounded_and_consumes_only_a_real_lock_check ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_wait::tests::relock_restarts_stability_without_extending_the_deadline ... ok' "$work/lock-tool.log"
  grep -Fxq 'test default_file::tests::changed_default_before_or_after_sampling_never_rebinds ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::default_file_lock_is_independent_of_screen_and_never_claims_signing ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::recheck_requires_full_window_and_catches_final_screen_or_file_relock ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::recheck_does_not_extend_deadline_or_accept_ambiguous_samples ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::joint_recheck_is_opt_in_and_keeps_the_original_scope ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::cycle_requires_a_clear_baseline_and_an_actual_screen_lock ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::cycle_preserves_first_return_and_restarts_stability_on_relock ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::cycle_rejects_lost_context_and_skips_ambiguous_return_samples ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::cycle_only_exposes_one_source_and_consumes_a_failed_attempt ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::default_file_modes_are_separate_one_shot_and_ignore_signing_requests ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::review_restarts_on_either_lock_and_excludes_boundary_reads ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::review_never_falls_back_to_a_file_or_a_new_console ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::review_rejects_lost_files_sleep_and_late_samples ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::signing_review_requires_its_own_connection_and_never_reads_the_default_file ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::screen_lock_is_retained_without_ending_the_file_watch ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::missing_or_changing_console_never_attributes_a_lock_to_another_user ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_watch::tests::file_loss_deadlines_and_gaps_never_publish_a_late_lock ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::file_watch_is_opt_in_scoped_and_spent_even_after_interruption ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_wait::tests::failures_and_sleep_never_count_as_a_stable_keychain ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::signing_requires_opt_in_and_never_reads_the_default_or_an_argument ... ok' "$work/lock-tool.log"
  grep -Fxq 'test signing_policy::tests::separate_sleep_timeout_and_unknown_without_assuming_signing_access ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::policy_only_has_no_desktop_or_default_keychain_access ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::signing_rejects_retargeted_parent_until_reconnect ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::cancelled_wait_consumes_lock_and_does_not_reply_or_replay ... ok' "$work/lock-tool.log"
  grep -Fxq 'test desktop::tests::stable_clear_preserves_partial_ping_and_never_resumes_input ... ok' "$work/lock-tool.log"
  grep -Fxq 'test tests::status_and_wait_never_accept_a_command_or_path ... ok' "$work/lock-tool.log"
  grep -Fxq 'test tests::a_missing_baseline_never_prompts_and_failed_samples_are_private ... ok' "$work/lock-tool.log"
  cargo test --locked --offline --manifest-path devkey/Cargo.toml --example devkey-paired-check | tee "$work/paired-tool.log"
  grep -Fxq 'test paired::preview_check_is_read_only_and_rejects_unbound_or_changed_targets ... ok' "$work/paired-tool.log"
  grep -Fxq 'test tests::private_preview_socket_must_belong_to_the_user ... ok' "$work/paired-tool.log"
  grep -Fxq 'test preview::signature_must_have_one_matching_identifier_and_one_adhoc_marker ... ok' "$work/paired-tool.log"
  cargo build --locked --offline --manifest-path devkey/Cargo.toml --example devkey-lock-check --example devkey-paired-check
  python3 -I .github/kit/check-lock-tool.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check"
  cargo build --locked --manifest-path integrations/ui-checkpoints/Cargo.toml --example devkey-ui-rehearse --example devkey-ui-steps
  bash .github/kit/check-ui-checkpoints.sh "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check"
  python3 -I .github/kit/check-ui-review.py "$CARGO_TARGET_DIR/debug/examples/devkey-ui-rehearse" --codex
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check"
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --signing-policy
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --signing-review
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --signing-watch
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --codex --signing-policy
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --codex --signing-review
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --codex --signing-watch
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --screen-only
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --screen-watch
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --codex --default-watch
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --codex --default-review
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --codex --default-cycle
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --codex --signing-cycle
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --codex --screen-only
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --codex --screen-watch
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --codex
  python3 -I .github/kit/check-desktop-mcp.py "$CARGO_TARGET_DIR/debug/examples/devkey-lock-check" --codex --signing
  python3 -I .github/kit/check-paired-tool.py "$CARGO_TARGET_DIR/debug/examples/devkey-paired-check"
  for check in locked::locked_samples_require_same_session_continuity_and_order \
      locked::locked_worker_catches_breaks_between_synchronous_samples \
      denial_never_performs_even_after_approval_or_lost_evidence \
      locked_readback_requires_one_restored_attempt_on_this_preview \
      locked_probe_stops_before_effect_on_early_approval_or_missing_evidence \
      wake_evidence_requires_the_exact_cause_and_request; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  grep -Fxq 'Codex paired preflight: bound simulated SOCKS ready without changing the audit.' "$work/codex.log"
  grep -Fxq 'Codex paired denial: two signed refusals and zero SOCKS attempts verified.' "$work/codex.log"
  grep -Fxq 'Codex lock rehearsal: seven simulated checkpoints, phone revocation and local SOCKS recovery verified.' "$work/codex.log"
  grep -Fxq 'Codex network preflight: wrong target rejected, clean baseline without a request, current task preserved.' "$work/codex.log"
  for check in bridge_check::tests::bridge_check_is_single_use_short_lived_session_bound_and_bounded \
      bridge_check::tests::bridge_check_only_targets_loopback_or_explicit_pairing_host \
      bridge_check::tests::refresh_code_tracks_only_the_latest_ready_inbox \
      refresh_code_matches_sealed_inbox_only_after_reader_verification \
      qr::refresh::tests::refresh_checks_identity_mode_lifetime_and_format \
      qr::refresh::tests::refresh_code_requires_click_and_expires \
      tests::reader::refresh_code_is_transient_and_never_grants_access \
      services::bridge::tests::bridge_check_messages_bind_route_mode_exit_and_signed_read_age; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  grep -Fxq 'Phone bridge check: encrypted loopback verified, forged inbox and echo refused, signed read observed, stop detected.' "$work/codex.log"
  for check in binding::doctor::tests::doctor_requires_the_exact_bound_entry_ignoring_other_user_tables \
      binding::plan::tests::plans_require_consistent_system_targets_and_approval_limits \
      binding::doctor::tests::doctor_skips_unsafe_config_files_and_never_follows_links \
      scripts::tests::script_picker_reports_lines_clears_and_cancels \
      scripts::tests::script_file_bounds_privacy_and_links \
      scripts::tests::bound_picker_clears_stale_reports_and_keeps_network_opt_in_separate \
      scripts::tests::script_check_filters_comments_and_discards_changed_files \
      scripts::plan::tests::plans_reject_mixed_modes_mismatched_lines_limits_and_injected_fields \
      services::codex::tests::doctor_messages_reject_wrong_mode_injected_text_and_invalid_exit_status \
      services::codex::tests::reviewed_system_copy_rejects_preview_bad_digests_and_extra_clipboard_data \
      services::enrollment::tests::enrollment_binds_project_role_order_and_replacement \
      services::enrollment::tests::enrollment_rejects_unexpected_helper_receipts \
      services::enrollment::tests::enrollment_requires_visible_current_review_before_initialization \
      services::enrollment::tests::enrollment_replacement_forgets_confirmation_on_key_edit \
      screen_sharing::tests::only_system_client_locations_are_considered \
      screen_sharing::tests::owner_opens_only_local_sharing_controls_without_a_destination \
      lock_hint::tests::lock_hint_accepts_only_the_matching_real_service_mode \
      lock_hint::tests::hour_requires_exact_opt_in_expires_and_never_rearms_or_extends \
      build_hint::tests::build_probe_requires_same_private_default_before_and_after_each_read \
      build_hint::tests::selected_file_requires_a_single_private_database_and_stops_on_replacement \
      lock_hint::tests::selected_file_picker_requires_pairing_and_forgets_cancelled_or_rejected_paths \
      lock_hint::tests::quiet_selected_file_rejects_default_samples_paths_alerts_and_long_sessions \
      tests::reader::overview::screens::selected_file_is_distinct_from_default_and_stale_or_mixed_labels_are_hidden \
      lock_hint::tests::build_hint_needs_exact_consent_and_discards_partial_samples \
      lock_hint::tests::quiet_build_hint_never_extends_or_mixes_with_ordinary_sharing_or_alerts \
      lock_hint::tests::file_locks_are_independent_of_desktop_locks_and_do_not_outlive_sharing \
      tests::reader::overview::screens::paired_recheck_separates_file_and_screen_episodes_per_machine \
      tests::reader::overview::screens::file_watch_tracks_short_locks_and_forgets_them_on_handoff \
      tests::reader::overview::screens::inconsistent_file_history_hides_file_readings_without_hiding_a_desktop_lock \
      build_hint_pairs_equal_length_states_only_in_authenticated_inbox \
      tests::reader::overview::screens::build_hint_is_per_mac_transient_and_cannot_authorize \
      tests::reader::overview::screens::build_hint_handoff_drops_file_state_and_ignores_unsupported_values \
      lock_hint::tests::hour_requires_exact_ack_before_publishing_and_cannot_restart_on_clock_changes \
      lock_hint::tests::stop_during_sampling_discards_handshake_or_pending_lock_bit \
      lock_hint::tests::lock_notice_requires_fresh_baseline_and_continuous_samples \
      lock_hint::tests::build_alert_only_tracks_screen_after_both_opt_ins_and_expires_with_file \
      lock_hint::tests::build_reminder_choices_require_a_phone_and_explicit_selection \
      lock_hint::tests::file_notice_needs_distinct_consent_and_continuous_file_lock \
      lock_hint::tests::file_only_choices_are_separate_from_screen_reminders_and_cancel_cleanly \
      file_only_notice_binds_source_signature_and_spends_without_file_metadata \
      tests::reader::file_notice_signs_only_for_matching_unlocked_files_in_a_fresh_window \
      build_alert_delivery_contains_no_file_fields_and_requires_a_screen_lock \
      tests::reader::build_alert_keeps_file_status_in_manual_inbox_and_requires_separate_consent \
      lock_notice_requires_both_opt_ins_and_is_spent_before_delivery \
      alerts::lock_notice_yields_to_grants_and_cannot_follow_a_new_registration \
      notify::tests::http2_alert_has_no_identifiers_or_approval_action_in_payload \
      tests::reader::lock_notice_requires_active_enrollment_and_separate_phone_consent \
      lock_hint::tests::lock_hint_continuity_rotates_only_on_new_lock_or_sharing_window \
      lock_hint::tests::lock_hint_requires_bound_live_publisher_and_never_extends_its_window \
      lock_hint_only_reaches_signed_inbox_while_local_publisher_is_connected \
      lock_hint::tests::sends_only_lock_bit_after_handshake_and_stops_on_session_change \
      lock_hint::tests::sharing_control_is_opt_in_requires_phone_and_preserves_stop \
      tests::reader::overview::desktop_help_before_pairing_ignores_links_and_leaves_setup_intact \
      tests::reader::overview::desktop_help_discards_stale_review_and_never_connects_or_approves \
      tests::reader::overview::screens::build::requires_four_new_reads_of_the_chosen_file_kind_after_handoff \
      tests::reader::overview::screens::build::stops_on_current_or_between_read_locks_of_either_kind \
      tests::reader::overview::screens::build::never_substitutes_another_file_or_assumes_a_legacy_sample_is_stable \
      tests::reader::overview::screens::build::rejects_pair_mode_and_cancels_on_interruption_or_late_read \
      tests::reader::overview::screens::after_sharing::uses_four_fresh_paired_reads_after_return_without_grant_or_restart \
      tests::reader::overview::screens::after_sharing::stops_at_first_current_or_transient_lock_on_either_mac \
      tests::reader::overview::screens::after_sharing::no_partial_result_on_legacy_changed_missing_or_late_peer \
      tests::reader::overview::screens::after_sharing::one_mac_recheck_cancels_on_interrupt_or_missed_round \
      tests::reader::overview::screens::after_sharing::one_mac_retains_short_keychain_lock_warning_until_report_expires \
      tests::reader::overview::screens::one_mac_watch_remembers_a_sampled_lock_only_until_handoff \
      tests::reader::overview::screens::two_mac_recheck_reports_a_lock_between_clear_samples_only_on_the_matching_mac \
      tests::reader::overview::screens::two_mac_watch_discards_both_readings_on_changed_window_or_inconsistent_markers \
      tests::reader::overview::screens::one_mac_observation_requires_verified_mode_and_separate_read \
      tests::reader::overview::screens::one_mac_handoff_discards_hints_and_rechecks_for_relock_without_approval \
      tests::reader::overview::screens::one_mac_observation_reads_only_chosen_site_and_preserves_active_mac \
      tests::reader::overview::screens::one_mac_recheck_stops_on_missing_hint_late_reply_and_interruption \
      tests::reader::overview::screens::two_mac_handoff_returns_to_same_pair_without_refresh_or_approval \
      tests::reader::overview::screens::two_mac_handoff_rejects_expired_changed_and_unavailable_pairs \
      tests::reader::overview::screens::two_mac_handoff_drops_late_reply_and_preserves_reversed_order \
      tests::reader::overview::screens::two_mac_recheck_reports_changes_then_forgets_both_readings \
      tests::reader::overview::screens::two_mac_recheck_after_handoff_uses_only_fresh_hints \
      tests::reader::overview::screens::two_mac_recheck_stops_before_second_read_on_interruption_or_late_wakeup \
      tests::reader::overview::screens::two_mac_recheck_rejects_partial_and_timed_out_second_round \
      tests::reader::overview::screens::two_mac_single_check_revalidates_after_return_and_never_retries \
      tests::reader::overview::screens::two_mac_watch_distinguishes_transient_locks_and_never_approves \
      tests::reader::overview::screens::two_mac_watch_stops_on_missing_hints_or_late_replies \
      tests::reader::overview::screens::two_mac_watch_interruptions_discard_both_results_without_restart \
      tests::reader::overview::screens::two_mac_watch_has_a_fixed_budget_and_drops_old_observations \
      tests::reader::overview::screens::two_mac_watch_contacts_only_the_chosen_pair_and_preserves_original_selection \
      tests::reader::overview::lock_hint_is_per_verified_site_transient_and_cannot_approve \
      awake::tests::idle_deadline_never_extends_or_restarts_after_clock_drift \
      awake::tests::owner_can_stop_from_overview_and_mode_switch_ends_idle_hold \
      tests::window; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  grep -Fxq 'Codex doctor: user TOML matched, six profile errors and missing profile refused, stop detected, files unchanged.' "$work/codex.log"
  grep -Fxq 'Codex profile check: real CLI entry matched, stale binding and extra environment refused, stop reported.' "$work/codex.log"
  echo 'Verified selected Codex profile and per-target preflight before any phone request.'
  grep -Fxq 'Codex full wait: 50 seconds elapsed, same pending request and unchanged deadline verified.' "$work/codex.log"
  grep -Fxq 'Codex policy review: five offline system candidates and paired phone fingerprint verified.' "$work/codex.log"
  grep -Fq 'Codex request_grant: isolated decision, one local verification, retirement and retry recovery passed' "$work/codex.log"
  grep -Fxq 'Codex grant guard: stale submission rejected after finish, explicit fresh request accepted.' "$work/codex.log"
  grep -Fxq 'Codex grant declaration: matched signed scope and receipts, private link and audit excluded the declaration.' "$work/codex.log"
  grep -Fxq 'Codex grant profiles: selected second profile, matched revised iPhone link and retired one test token.' "$work/codex.log"
  grep -Fq 'Codex network rounds: three HTTPS cycles, fixed expiry and stale cleanup rejection passed' "$work/codex.log"
  for check in round_readback_is_private_and_expires_at_the_next_reservation \
      lost_round_baseline_cannot_revive_after_settings_or_audit_recover \
      round_readback_distinguishes_history_from_current_baseline_and_permission \
      round_readback_rechecks_wake_expiry_and_journal_after_os_read \
      network_probe::recovery::tests::only_distinct_live_rounds_can_be_recorded \
      network_probe::recovery::tests::stale_refusals_require_an_explicit_reply_and_a_matching_final_round \
      network_probe::recovery::tests::denial_requires_a_zero_attempt_report_without_a_round \
      checks::ambiguous_round_stops_before_next_enable_and_attempts_cleanup; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  grep -Fxq 'Codex round readback: three discarded HTTPS restore replies recovered with no duplicate changes.' "$work/codex.log"
  echo 'Verified per-round restore receipts and live network baseline checks.'
  for check in guarded_step_network_rejects_delayed_calls_between_rounds_and_preserves_recovery \
      guarded_step_rejects_ambiguous_inputs_wrong_connections_and_expired_counts \
      guarded_step_replays_exactly_once_without_spending_the_next_restart \
      guarded_step_stops_after_failed_effect_or_missing_audit; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  grep -Fxq 'Codex restart receipts: 0, 1 and 2 simulated steps verified, replay excluded, approval and revocation matched after finish.' "$work/codex.log"
  grep -Fxq 'Codex guarded steps: two restarts and three HTTPS cycles, stale counts and guard downgrade refused, receipts verified.' "$work/codex.log"
  echo 'Verified step receipts and remaining-use checks for restarts and network changes.'
  grep -Fxq 'Verified pending-only iPhone lookup and refusal after approval.' "$work/codex.log"
  for check in review_links_bound_to_pending_session_mode_and_unchanged_reason \
    qr::tests::review_uri_decodes_from_rendered_modules \
    tasks::tests::pending_review_qr_toggles_locally_without_sending_a_command \
    tests::reader::review_link_requires_refresh_and_selection_then_never_falls_back \
    tests::reader::review_link_cancel_is_offline_and_mode_or_reason_mismatch_shows_no_decisions
  do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  grep -Fxq 'Codex request guard: delayed HTTPS and ticket proposals refused after finish, read-only receipts matched.' "$work/codex.log"
  grep -Fxq 'Codex guarded finish: stale id refused during HTTPS, restoration and receipt replay verified.' "$work/codex.log"
  for check in local_revoke_binds_mode_id_and_latest_reason_and_blocks_late_approval \
      local_revoke_isolates_parallel_work_and_reports_restore_to_phone \
      local_revoke_never_skips_recovery_on_audit_loss_or_retries_a_conflict \
      local_revoke_retires_test_token_without_pausing_environment \
      local_revoke_system_policy_handles_both_orderings_without_real_network_changes \
      tasks::tests::local_revoke_requires_confirmation_and_shows_simulated_recovery \
      tasks::tests::local_revoke_never_claims_success_for_other_or_inconsistent_receipts; do
    grep -Fxq "test $check ... ok" "$work/tests.log"
  done
  grep -Fxq 'Codex finished recovery: 20 final rounds, 10 stale refusals and 5 denial receipts on the original connection.' "$work/codex.log"
  grep -Fxq 'Codex acceptance: 20 final rounds, 10 stale round refusals and 5 denials verified.' "$work/codex.log"
  grep -Fxq 'Codex recovery verified three matching restored preview samples' "$work/codex.log"
  grep -Fxq 'Codex recovery-only profile: independent binding, final round and unchanged audit verified.' "$work/codex.log"
  grep -Fxq 'Codex round recovery: only the last HTTPS round matched after finish.' "$work/codex.log"
  grep -Fxq 'Codex local revoke: VPN restored, later round refused and encrypted phone readback verified.' "$work/codex.log"
  echo 'Verified scoped Mac revocation and recovery without stopping unrelated tasks.'
  grep -Fxq 'Codex recovery: local readback verified after 25 simulated network tasks.' "$work/codex.log"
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
  grep -Fxq 'Codex startup baseline: exact simulated VPN rechecked without a task or audit change.' "$work/codex.log"
  grep -Fxq 'Codex startup profile read no event and granted no permission to resume.' "$work/codex.log"
  grep -Fxq 'test codex_discovers_and_calls_devkey ... ok' "$work/codex.log"
  grep -Fxq 'Codex deploy: opt-in local inspection matched the pinned Hayabuild repository, issuer and separate CI page.' "$work/codex.log"
  grep -Fxq 'Codex deploy: GitHub and Hayabuild profiles expose only check_deploy and reject mismatched pages.' "$work/codex.log"
  for check in approval_pages_are_pinned_independently_of_the_issuer \
      hayabuild_requires_exact_source_forge_repository_check_and_current_rule \
      reads_five_hayabuild_views_from_the_pinned_shipkey_issuer \
      split_page_mcp_only_queries_the_issuer_and_never_uses_returned_links; do
    grep -Fxq "test deploy::tests::$check ... ok" "$work/tests.log"
  done
)
verify
echo 'Rechecked source, manifest and ZIP after regression tests.'
