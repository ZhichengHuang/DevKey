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
      if [[ "$scenario" == pending && "$polls" -lt 3 ]]; then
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
for scenario in completed older missing stale delayed pending lag never timeout cancelled failure fork branch expired duplicate error; do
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
    match_build check Example devkey' > "$work/log"
  code=$?
  set -e
  case "$scenario" in
    completed|delayed|pending|lag|missing|older)
      test "$code" = 0
      read -r run sha artifact hash < "$work/selected"
      test "$run $sha $artifact $hash" = "22 $head 33 $digest"
      if [[ "$scenario" = delayed ]]; then test "$(cat "$work/waited")" = 1; fi
      if [[ "$scenario" = lag || "$scenario" = pending ]]; then test "$(cat "$work/waited")" = 3; fi
      ;;
    *) test "$code" != 0; test ! -e "$work/selected" ;;
  esac
  if [[ "$scenario" = never ]]; then test "$(cat "$work/waited")" = 3; fi
done
echo 'Verified build matching, bounded queue handling and refusal of unverified artifacts.'
