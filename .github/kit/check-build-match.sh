#!/usr/bin/env bash
# No tokens or downloads. Only a successful run may be selected, even when
# queued, completed and failed runs overlap while a new kit is being built.
set -euo pipefail
source .github/kit/match-build.sh
GITHUB_REPOSITORY=demo/repo
api="repos/$GITHUB_REPOSITORY/actions"
head=$(git rev-parse HEAD)
digest="sha256:$(printf '%064d' 1)"
base=$(mktemp -d)
sleep() {
  test "$1" = 30
  case "$scenario" in
    delayed) test "$polls" = 0 ;;
    slow-mac|overdue)
      # Advance the shell clock instead of actually occupying a runner.
      case "$polls" in
        0) SECONDS=$((SECONDS + 14 * 60)) ;;
        1) SECONDS=$((SECONDS + 9 * 60)) ;;
        2) test "$scenario" = slow-mac || return 1 ;;
        *) return 1 ;;
      esac
      ;;
    pending|lag|never) test "$polls" -lt 3 ;;
    *) return 1 ;;
  esac
  polls=$((polls + 1))
  echo "$polls" > "$work/waited"
}
gh() {
  case "$2" in
    */runs/22/artifacts)
      if [[ "$scenario" == never || "$scenario" == lag && "$polls" == 2 ]]; then
        echo '{"artifacts":[]}'
        return
      fi
      jq -nc --arg name "Example-$head" --arg digest "$digest" --arg scenario "$scenario" '
        {artifacts:[{id:33,name:$name,digest:$digest,expired:($scenario=="expired")}]}
        | if $scenario=="duplicate" then .artifacts += .artifacts else . end'
      ;;
    */workflows/check.yml/runs\?*)
      local state=completed result=success branch=main repo=$GITHUB_REPOSITORY
      if [[ "$scenario" == lag && "$polls" == 1 ||
            "$scenario" == missing && "$2" == *status=success* ||
            "$scenario" == older && "$2" != *status=success* ]]; then
        echo '{"workflow_runs":[]}'
        return
      fi
      if [[ "$scenario" =~ ^(slow-mac|overdue)$ && "$polls" -lt 3 ]]; then
        if [[ "$polls" = 0 ]]; then state=queued; else state=in_progress; fi
        result=null
      elif [[ "$scenario" == pending && "$polls" -lt 3 ]]; then
        # Runs serialized by checks-main wait in pending before runner assignment.
        case "$polls" in
          0) state=pending ;;
          1) state=queued ;;
          2) state=in_progress ;;
        esac
        result=null
      elif [[ "$scenario" == cancelled ]]; then
        result=cancelled
      elif [[ "$scenario" =~ ^(delayed|lag|never)$ && "$polls" == 0 || "$scenario" = timeout ]]; then
        state=queued
        result=null
      elif [[ "$scenario" = failure || "$scenario" == stale && "$2" != *status=success* ]]; then result=failure
      elif [[ "$scenario" = fork ]]; then repo=other/repo
      elif [[ "$scenario" = branch ]]; then branch=different
      elif [[ "$scenario" = error ]]; then return 3
      fi
      jq -nc --arg state "$state" --arg result "$result" --arg branch "$branch" --arg repo "$repo" --arg head "$head" '
        {workflow_runs:[{id:22,head_sha:$head,path:".github/workflows/check.yml",
        status:$state,conclusion:(if $result=="null" then null else $result end),
        head_branch:$branch,repository:{full_name:"demo/repo"},head_repository:{full_name:$repo},event:"push"}]}'
      ;;
    *) return 2 ;;
  esac
}
for scenario in completed older missing stale delayed pending slow-mac overdue lag never timeout cancelled failure fork branch expired duplicate error; do
  work="$base/$scenario"
  mkdir "$work"
  # Execute in a fresh shell so testing the exit status cannot disable errexit.
  export -f gh sleep
  export work scenario head digest GITHUB_REPOSITORY api
  set +e
  bash -euo pipefail -c '
    source .github/kit/match-build.sh
    polls=0
    if [[ "$scenario" == timeout ]]; then match_deadline=$SECONDS; fi
    # Simulate a component that already used 12 minutes of the shared budget.
    if [[ "$scenario" == overdue ]]; then SECONDS=$((SECONDS + 12 * 60)); fi
    match_build check Example devkey' > "$work/log"
  code=$?
  set -e
  case "$scenario" in
    completed|delayed|pending|slow-mac|lag|missing|older)
      test "$code" = 0
      read -r run sha artifact hash < "$work/selected"
      test "$run $sha $artifact $hash" = "22 $head 33 $digest"
      if [[ "$scenario" = delayed ]]; then test "$(cat "$work/waited")" = 1; fi
      if [[ "$scenario" =~ ^(lag|pending|slow-mac)$ ]]; then test "$(cat "$work/waited")" = 3; fi
      ;;
    *) test "$code" != 0; test ! -e "$work/selected" ;;
  esac
  if [[ "$scenario" = overdue ]]; then
    test "$(cat "$work/waited")" = 2
    grep -q "Timed out waiting" "$work/log"
  fi
  if [[ "$scenario" = never ]]; then test "$(cat "$work/waited")" = 3; fi
done
echo 'Verified build matching, bounded queue handling and refusal of unverified artifacts.'

# A manual rebuild must be tied to this run's exact successful job outputs.
# Do not consult older runs even if one of the outputs is missing.
(
  GITHUB_EVENT_NAME=workflow_dispatch
  GITHUB_REF=refs/heads/main
  GITHUB_RUN_ID=55
  GITHUB_REPOSITORY_ID=66
  GITHUB_SHA="$head"
  DEVKEY_CHECK_ARTIFACT=71
  DEVKEY_PHONE_ARTIFACT=72
  DEVKEY_EDGE_ARTIFACT=73
  DEVKEY_ACCOUNTS_ARTIFACT=74
  gh() {
    [[ "$1" == api && "$2" == "$api/artifacts/$expected" ]] || return 3
    if [[ "$scenario" == failure ]]; then return 8; fi
    jq -nc --arg id "$expected" --arg name "$prefix-$head" --arg sha "$head" \
      --arg digest "$digest_fixture" --arg scenario "$scenario" '
        {id:($id|tonumber),name:$name,digest:$digest,expired:false,
          workflow_run:{id:55,repository_id:66,head_repository_id:66,head_sha:$sha,head_branch:"main"}}
        | if $scenario=="wrong-id" then .id=75
          elif $scenario=="wrong-run" then .workflow_run.id=56
          elif $scenario=="wrong-repo" then .workflow_run.repository_id=67
          elif $scenario=="fork" then .workflow_run.head_repository_id=67
          elif $scenario=="branch" then .workflow_run.head_branch="feature"
          elif $scenario=="revision" then .workflow_run.head_sha="unbuilt"
          elif $scenario=="wrong-name" then .name="different"
          elif $scenario=="expired" then .expired=true
          elif $scenario=="missing" then del(.workflow_run)
          elif $scenario=="duplicate" then .,.
          elif $scenario=="digest" then .digest="bad"
          else . end'
  }
  digest_fixture="$digest"
  for component in check phone edge accounts; do
    case "$component" in
      check) expected=71 ;;
      phone) expected=72 ;;
      edge) expected=73 ;;
      accounts) expected=74 ;;
    esac
    for scenario in ok wrong-id wrong-run wrong-repo fork branch revision wrong-name expired missing duplicate digest failure; do
      work="$base/fresh-$component-$scenario"
      mkdir "$work"
      if current_build "$component" Example; then
        test "$scenario" = ok
        test "$(cat "$work/selected")" = "55 $head $expected $digest_fixture"
      else
        test "$scenario" != ok
        test ! -e "$work/selected"
      fi
    done
  done
  work="$base/invalid-output"
  mkdir "$work"
  scenario=ok
  for DEVKEY_ACCOUNTS_ARTIFACT in "" 0 1e2 "../74" "74/zip" "74 75"; do
    if current_build accounts Example; then exit 1; fi
  done
  DEVKEY_ACCOUNTS_ARTIFACT=74
  if current_build unknown Example; then exit 1; fi
  GITHUB_EVENT_NAME=push
  if current_build accounts Example; then exit 1; fi
  GITHUB_EVENT_NAME=workflow_dispatch
  GITHUB_REF=refs/heads/other
  if current_build accounts Example; then exit 1; fi
  test ! -e "$work/selected"
)
echo 'Verified current-run artifact selection for all four fresh builds and refusal of mismatches.'
