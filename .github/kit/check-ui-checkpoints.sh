#!/usr/bin/env bash
# Uses two independent local processes. Never starts SSH or runs a UI action.
set -euo pipefail
test -x "$1"
export DEVKEY_CHECK_OBSERVER="$1"
manifest=integrations/ui-checkpoints/Cargo.toml
log="$(mktemp)"
cargo fmt --manifest-path "$manifest" --check
cargo test --locked --manifest-path "$manifest" --doc
cargo test --locked --manifest-path "$manifest" --all-targets | tee "$log"
for name in both_observers_are_checked_before_and_after_each_action \
  supervised_cycle_needs_clear_start_current_target_lock_and_fifteen_more_seconds \
  supervised_cycle_rejects_the_wrong_mac_gaps_and_relock_on_the_last_sample \
  supervised_cycle_never_extends_the_deadline_or_joins_separate_locks \
  continuous_return_requires_lock_evidence_and_a_full_clear_window \
  continuous_return_rejects_a_relock_on_either_side_and_lost_coverage \
  continuous_return_does_not_reset_the_deadline_for_verification \
  lock_between_steps_stops_before_creating_the_future \
  post_check_does_not_confirm_or_replay_the_last_action \
  reject_malformed_stale_and_contradictory_observations \
  timeout_stops_the_pair_and_a_lock_does_not_wait_for_a_stalled_peer \
  startup_observes_either_mac_before_the_other_handshake_finishes \
  wait_counts_a_relock_within_an_unchanged_round_on_either_mac \
  wait_discards_an_unpaired_relock_when_the_peer_stalls \
  startup_history_retains_only_complete_joint_readings_without_starting_a_wait \
  startup_wait_requires_a_current_lock_in_the_joint_reading \
  startup_finishes_in_flight_reads_before_creating_a_run \
  startup_keeps_one_budget_and_bounds_the_first_status_read \
  startup_rejects_a_reply_that_aged_out_before_join \
  monitor_requires_a_complete_interval_and_reports_either_lock_without_peer_delay \
  monitor_rejects_gaps_and_invalid_peers_before_any_heartbeat \
  monitor_stops_at_the_gap_limit_and_cancellation_closes_both_pipes \
  monitor_never_extends_the_shared_deadline \
  live_review_covers_operator_time_and_keeps_position_without_replaying \
  live_review_refuses_interruptions_before_during_and_after_confirmation \
  live_review_validates_decision_and_never_extends_the_original_deadline \
  live_review_cancellation_drops_the_prompt_and_prevents_any_replay \
  reviewed_restart_keeps_plan_position_and_checks_the_same_new_pipes \
  reviewed_restart_rejects_wrong_scope_step_phase_and_expiry \
  reviewed_restart_refuses_relock_or_loss_on_either_side \
  reviewed_restart_excludes_unfinished_actions_and_incomplete_reviews \
  live_checks_refresh_the_first_reply_before_starting_or_confirming_an_action \
  live_monitor_rechecks_the_responding_mac_while_the_other_stalls \
  live_wait_never_loses_a_transient_lock_during_a_refresh \
  live_join_rejects_a_reply_that_went_stale_during_an_in_flight_refresh \
  follow_reports_a_lock_before_the_stalled_peer_and_never_reconnects \
  follow_keeps_both_pipes_and_restarts_the_clear_period_on_either_mac \
  follow_initial_lock_and_coverage_loss_never_return_to_watching \
  follow_refresh_at_the_review_boundary_cannot_skip_a_relock \
  follow_cannot_finish_with_a_stalled_final_notice \
  follow_requires_a_lock_and_shares_one_deadline_across_the_pause \
  recheck_requires_five_seconds_after_both_connections_are_ready \
  recheck_stops_on_either_lock_even_during_setup_or_the_final_round \
  recheck_rejects_lost_coverage_and_drops_both_observers_on_cancel \
  wait_tracks_both_macs_and_resets_after_a_transient_lock \
  wait_handles_one_locked_peer_and_requires_a_real_initial_lock \
  wait_stops_on_lost_coverage_without_falling_back_to_one_mac \
  wait_deadline_is_shared_and_not_extended_by_status_changes \
  step_review_retains_both_connections_and_never_starts_a_blocked_action \
  step_review_preserves_uncertain_success_after_a_transient_lock \
  step_review_reports_a_lock_before_a_stalled_peer_and_rejects_lost_coverage \
  step_review_timeout_cancellation_or_action_error_ends_the_run \
  guarded_review_cancels_before_notice_and_does_not_wait_for_a_stalled_peer \
  guarded_review_observes_a_relock_on_the_other_mac_without_replaying \
  guarded_review_distinguishes_both_boundaries_and_retains_only_checked_success \
  guarded_review_shares_the_deadline_and_rejects_lost_coverage_or_cancellation \
  monitored_drops_the_pending_wait_on_either_lock_without_waiting_for_the_peer \
  monitored_prefers_observation_over_a_tied_wakeup_and_rechecks_after_success \
  monitored_keeps_both_connections_only_on_success_and_never_retries \
  monitored_ends_on_lost_coverage_cancellation_gap_or_fixed_deadline \
  action_failures_and_cancellation_permanently_end_the_run; do
    grep -Fxq "test tests::$name ... ok" "$log"
done
grep -Fxq 'test recovery::tests::suspension_or_reversed_clocks_invalidate_the_wait ... ok' "$log"
grep -Fxq 'test recovery::tests::review_rejects_either_stale_peer_even_after_a_recent_join ... ok' "$log"
grep -Fxq 'test recovery::tests::exited_observer_stops_pending_work_and_prevents_review ... ok' "$log"
grep -Fxq 'test second_observer_has_a_fixed_destination_and_no_interactive_fallback ... ok' "$log"
grep -Fxq 'test tests::steps_require_fixed_scope_count_and_explicit_review ... ok' "$log"
grep -Fxq 'test tests::pipes_reject_truncated_and_overlong_messages ... ok' "$log"
test_name=tests::two_local_helpers_use_only_the_screen_watch_protocol
cargo test --locked --manifest-path "$manifest" --lib -- --nocapture --ignored --exact "$test_name" | tee "$log"
grep -Fxq "test $test_name ... ok" "$log"
echo 'Verified cooperative Rust UI steps and two local observer processes.'
demo="$(dirname "$1")/devkey-ui-rehearse"
test -x "$demo"
"$demo" --help | grep -Fq 'step-pair'
"$demo" --help | grep -Fq 'devkey-ui-b'
for command in 'pair extra' 'local extra' 'other' ''; do
    if "$demo" "$command"; then exit 1; fi
done
for command in local pair step-local step-pair restart-local restart-pair restart-live-local restart-live-pair guard-local guard-pair guard-review-local guard-review-pair mcp-wait-local mcp-wait-pair mcp-return-local mcp-return-pair cycle-local cycle-pair mcp-cycle-local mcp-cycle-pair mcp-review-local mcp-review-pair recheck-local recheck-pair mcp-recheck-local mcp-recheck-pair wait-local wait-pair watch-local watch-pair follow-local follow-pair; do
    if "$demo" "$command" extra; then exit 1; else test "$?" = 1; fi
done
"$demo" --help | grep -Fq 'restart-live-pair'
"$demo" --help | grep -Fq 'guard-pair'
"$demo" --help | grep -Fq 'guard-review-pair'
"$demo" --help | grep -Fq 'watch-pair'
"$demo" --help | grep -Fq 'follow-pair'
"$demo" --help | grep -Fq 'mcp-wait-pair'
"$demo" --help | grep -Fq 'mcp-cycle-pair'
"$demo" --help | grep -Fq 'mcp-return-pair'
"$demo" --help | grep -Fq 'mcp-review-pair'
steps="$(dirname "$1")/devkey-ui-steps"
sdk=integrations/ui-checkpoints/examples/devkey_steps.py
if [[ "$(uname -s)" == Darwin && -f "$(dirname "$1")/devkey_steps.py" ]]; then
    sdk="$(dirname "$1")/devkey_steps.py"
fi
"$steps" --help | grep -Fq 'devkey-ui-b'
python3 -I .github/kit/check-ui-steps.py "$steps" "$sdk" | tee "$log"
grep -Fxq 'Verified script boundaries, interruption and no replay for local.' "$log"
if [[ "$(uname -s)" == Linux ]]; then
    grep -Fxq 'Verified terminal review with original observers for pair.' "$log"
    grep -Fxq 'Verified terminal review with original observers for local.' "$log"
    grep -Fxq 'Verified script boundaries, interruption and no replay for pair.' "$log"
fi
python3 -I .github/kit/check-ui-review.py "$demo"
python3 -I .github/kit/check-ui-restart.py "$demo"
python3 -I .github/kit/check-ui-wait.py "$demo"
status=0
"$demo" local > "$log" 2>&1 || status=$?
if [[ "$status" == 2 ]]; then
  grep -Eq 'Local (Unknown|Locked|Unavailable)|side: Local, reason: (Unknown|Locked|PreviouslyLocked|CoverageLost)' "$log"
  if [[ "$(uname -s)" == Linux ]]; then grep -q 'Local Unavailable.*completed=0' "$log"; fi
elif [[ "$status" == 0 && "$(uname -s)" == Darwin ]]; then
  grep -Fxq '演练 completed=20' "$log"
else
  echo "Unexpected rehearsal status $status" >&2
  exit 1
fi
echo "Local dry run status $status"
tail -1 "$log"
