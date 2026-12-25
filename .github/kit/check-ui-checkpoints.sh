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
  lock_between_steps_stops_before_creating_the_future \
  post_check_does_not_confirm_or_replay_the_last_action \
  reject_malformed_stale_and_contradictory_observations \
  timeout_stops_the_pair_and_a_lock_does_not_wait_for_a_stalled_peer \
  startup_observes_either_mac_before_the_other_handshake_finishes \
  startup_wait_requires_a_current_lock_in_the_joint_reading \
  startup_finishes_in_flight_reads_before_creating_a_run \
  startup_keeps_one_budget_and_bounds_the_first_status_read \
  startup_rejects_a_reply_that_aged_out_before_join \
  monitor_requires_a_complete_interval_and_reports_either_lock_without_peer_delay \
  monitor_rejects_gaps_and_invalid_peers_before_any_heartbeat \
  monitor_stops_at_the_gap_limit_and_cancellation_closes_both_pipes \
  monitor_never_extends_the_shared_deadline \
  wait_tracks_both_macs_and_resets_after_a_transient_lock \
  wait_handles_one_locked_peer_and_requires_a_real_initial_lock \
  wait_stops_on_lost_coverage_without_falling_back_to_one_mac \
  wait_deadline_is_shared_and_not_extended_by_status_changes \
  action_failures_and_cancellation_permanently_end_the_run; do
    grep -Fxq "test tests::$name ... ok" "$log"
done
grep -Fxq 'test recovery::tests::suspension_or_reversed_clocks_invalidate_the_wait ... ok' "$log"
grep -Fxq 'test second_observer_has_a_fixed_destination_and_no_interactive_fallback ... ok' "$log"
test_name=tests::two_local_helpers_use_only_the_screen_watch_protocol
cargo test --locked --manifest-path "$manifest" --lib -- --nocapture --ignored --exact "$test_name" | tee "$log"
grep -Fxq "test $test_name ... ok" "$log"
echo 'Verified cooperative Rust UI steps and two local observer processes.'
demo="$(dirname "$1")/devkey-ui-rehearse"
test -x "$demo"
"$demo" --help | grep -Fq 'devkey-ui-b'
for command in 'pair extra' 'local extra' 'other' ''; do
    if "$demo" "$command"; then exit 1; fi
done
for command in local pair wait-local wait-pair watch-local watch-pair; do
    if "$demo" "$command" extra; then exit 1; else test "$?" = 1; fi
done
"$demo" --help | grep -Fq 'watch-pair'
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
