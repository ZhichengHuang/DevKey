#!/usr/bin/env bash
# Run from the verified source root, with an independently verified preview
# helper. Do not register services or access any real user configuration.
set -euo pipefail
if [[ $# != 1 || $1 != /* || ! -f $1 || ! -x $1 || $EUID == 0 ]]; then
  echo "Run as a regular user with one absolute path to the preview helper." >&2
  exit 1
fi
suite=services::removal::tests
if ! log=$(DEVKEY_TEST_REMOVAL_HELPER="$1" cargo test --offline --locked \
    --manifest-path devkey/desktop/Cargo.toml --lib "$suite::removal_" \
    -- --ignored --test-threads=1 --show-output); then
  printf '%s\n' "$log" >&2
  exit 1
fi
printf '%s\n' "$log"
for case_name in removal_enrollment_matches_the_running_preview_before_and_after_replacement \
    removal_of_bound_profile_invalidates_desktop_script_plans \
    removal_survives_real_preview_restart_without_stopping_the_new_process \
    removal_restores_active_preview_and_confirms_revocation_over_the_encrypted_bridge; do
  grep -Fxq "test $suite::$case_name ... ok" <<< "$log"
done
grep -Fxq "Verified desktop script plans with an isolated bound preview and after profile removal." <<< "$log"
for operation in dns http https socks vpn; do
  grep -Fxq "Verified CLI stop failure and successful retry for network.$operation." <<< "$log"
  grep -Fxq "Verified private round recovery for network.$operation after MCP disconnect." <<< "$log"
  grep -Fxq "Verified desktop recovery readback for network.$operation after MCP disconnect." <<< "$log"
  for mode in normal 'explicit retry'; do
    grep -Fxq "Verified preview stop for network.$operation ($mode), signed recovery lookup and MCP refusal." <<< "$log"
  done
done
