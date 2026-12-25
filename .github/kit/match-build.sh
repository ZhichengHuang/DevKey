# Sourced by assemble.sh with errexit and pipefail. All components share one
# deadline. Hosted Apple Silicon runners can spend 15 minutes queued before
# the app build starts. Reserve 30 minutes of the 65-minute job for testing.
match_deadline=$((SECONDS + 35 * 60))

matching_runs() {
  local workflow="$1" state="$2" run sha
  shift 2
  # Use a single view for both pending and completed runs. GitHub's
  # success index can lag. Retain older successes, but never let an old
  # result supersede a queued rerun or a failure in the main list.
  jq -r --arg repo "$GITHUB_REPOSITORY" --arg state "$state" --arg path ".github/workflows/$workflow.yml" '
    .[] | select(.head_repository.full_name==$repo and .repository.full_name==$repo
      and .path==$path and .head_branch=="main" and (.event=="push" or .event=="workflow_dispatch"))
      | select(if $state=="success" then .conclusion=="success" and .status=="completed"
        else .conclusion==null and (.status=="pending" or .status=="in_progress" or .status=="queued") end)
      | [.id,.head_sha] | @tsv' "$work/run-index" > "$work/candidates"
  while read -r run sha; do
    [[ "$sha" =~ ^[a-f0-9]{40}$ && "$run" =~ ^[0-9]+$ ]] || exit 1
    git merge-base --is-ancestor "$sha" HEAD || continue
    git diff --quiet "$sha" HEAD -- ".github/workflows/$workflow.yml" "$@" || continue
    printf '%s %s\n' "$run" "$sha"
  done < "$work/candidates"
}

# A pending run can justify waiting. Only a completed success may supply bytes.
match_build() {
  local workflow="$1" prefix="$2" run sha item grace=0
  shift 2
  while true; do
    local url="$api/workflows/$workflow.yml/runs?branch=main&per_page=20"
    gh api "$url" > "$work/recent"
    gh api "$url&status=success" > "$work/success"
    jq -es '.[0].workflow_runs as $recent |
      $recent + [.[1].workflow_runs[] | .id as $id | select(all($recent[]; .id!=$id))]' \
      "$work/recent" "$work/success" > "$work/run-index"
    matching_runs "$workflow" pending "$@" > "$work/pending"
    matching_runs "$workflow" success "$@" > "$work/runs"
    while read -r run sha; do
      item="$(gh api "$api/runs/$run/artifacts" | jq -r --arg name "$prefix-$sha" '
        .artifacts[]|select(.name==$name and .expired==false)|[.id,.digest]|@tsv')"
      [[ -n "$item" ]] || continue
      [[ "$item" =~ ^[0-9]+[[:blank:]]sha256:[a-f0-9]{64}$ ]] || exit 1
      printf '%s %s %s\n' "$run" "$sha" "$item" > "$work/selected"
      return 0
    done < "$work/runs"
    # The active run can disappear before the filtered success list or
    # artifact index is updated. Retry only after observing a matching run.
    if [[ -s "$work/pending" ]]; then
      grace=2
    elif (( grace > 0 )); then
      grace=$((grace - 1))
    else
      echo "::error::No matching verified artifact. Run $workflow.yml on main, then repeat this job."
      exit 1
    fi
    if (( SECONDS + 30 > match_deadline )); then
      echo "::error::Timed out waiting for a verified artifact. Run $workflow.yml on main, then repeat this job."
      exit 1
    fi
    echo "Waiting for a matching $workflow.yml build. Checking again in 30 seconds."
    sleep 30
  done
}

# Manual full rebuilds use only the verified upload ID exported by each
# successful reusable job. The caller is still running, so its run cannot
# appear in the completed-success list above.
current_build() {
  local workflow="$1" prefix="$2" id digest
  case "$workflow" in
    check) id="${DEVKEY_CHECK_ARTIFACT:-}" ;;
    phone) id="${DEVKEY_PHONE_ARTIFACT:-}" ;;
    edge) id="${DEVKEY_EDGE_ARTIFACT:-}" ;;
    accounts) id="${DEVKEY_ACCOUNTS_ARTIFACT:-}" ;;
    *) return 1 ;;
  esac
  [[ "$GITHUB_EVENT_NAME" == workflow_dispatch && "$GITHUB_REF" == refs/heads/main &&
     "$GITHUB_SHA" =~ ^[a-f0-9]{40}$ && "$GITHUB_RUN_ID" =~ ^[1-9][0-9]*$ &&
     "$GITHUB_REPOSITORY_ID" =~ ^[1-9][0-9]*$ && "$id" =~ ^[1-9][0-9]*$ ]] || return 1
  digest=$(gh api "$api/artifacts/$id" | jq -ers \
    --arg id "$id" --arg name "$prefix-$GITHUB_SHA" --arg sha "$GITHUB_SHA" \
    --arg repo "$GITHUB_REPOSITORY_ID" --arg run "$GITHUB_RUN_ID" '
      select(length==1) | .[0] |
      select((.id|tostring)==$id and .name==$name and .expired==false and
        (.workflow_run.id|tostring)==$run and .workflow_run.head_sha==$sha and
        .workflow_run.head_branch=="main" and
        (.workflow_run.repository_id|tostring)==$repo and
        (.workflow_run.head_repository_id|tostring)==$repo) | .digest') || return 1
  [[ "$digest" =~ ^sha256:[a-f0-9]{64}$ ]] || return 1
  printf '%s %s %s %s\n' "$GITHUB_RUN_ID" "$GITHUB_SHA" "$id" "$digest" > "$work/selected"
}
