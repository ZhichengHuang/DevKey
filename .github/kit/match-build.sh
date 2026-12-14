# Sourced by assemble.sh with errexit and pipefail. All components share one
# deadline so the 30-minute job still has time to verify the resulting kit.
match_deadline=$((SECONDS + 720))

matching_runs() {
  local workflow="$1" state="$2" run sha filter=""
  shift 2
  if [[ "$state" == success ]]; then filter='&status=success'; fi
  gh api "$api/workflows/$workflow.yml/runs?branch=main&per_page=20$filter" |
    jq -r --arg repo "$GITHUB_REPOSITORY" --arg state "$state" --arg path ".github/workflows/$workflow.yml" '
    .workflow_runs[] | select(.head_repository.full_name==$repo and .repository.full_name==$repo
      and .path==$path and .head_branch=="main" and (.event=="push" or .event=="workflow_dispatch"))
      | select(if $state=="success" then .conclusion=="success" and .status=="completed"
        else .conclusion==null and (.status=="in_progress" or .status=="queued") end)
      | [.id,.head_sha] | @tsv' > "$work/candidates"
  while read -r run sha; do
    [[ "$sha" =~ ^[a-f0-9]{40}$ && "$run" =~ ^[0-9]+$ ]] || exit 1
    git merge-base --is-ancestor "$sha" HEAD || continue
    git diff --quiet "$sha" HEAD -- ".github/workflows/$workflow.yml" "$@" || continue
    printf '%s %s\n' "$run" "$sha"
  done < "$work/candidates"
}

# A pending run can justify waiting. Only the success query can select bytes.
match_build() {
  local workflow="$1" prefix="$2" run sha item
  shift 2
  while true; do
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
    if [[ ! -s "$work/pending" || $((SECONDS + 30)) -gt $match_deadline ]]; then
      echo "::error::No matching verified artifact. Run $workflow.yml on main, then repeat this job."
      exit 1
    fi
    echo "Waiting for a matching $workflow.yml build. Checking again in 30 seconds."
    sleep 30
  done
}
