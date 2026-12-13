#!/bin/bash
# Usage from a trusted repository root: bash /path/check-git.sh /absolute/path/devkey [--check]
# File names only. No Git commands run inside the scanner. A failed producer
# omits its final empty record so the scanner will not return a partial report.
set -euo pipefail
if [[ $# -lt 1 || $# -gt 2 || "$1" != /* || ! -x "$1" || ( $# -eq 2 && "$2" != --check ) ]]; then
  echo 'Expected an absolute DevKey helper path and optional --check' >&2
  exit 1
fi
if [[ "$EUID" == 0 || ( ! -d .git && ! -f .git ) ]]; then
  echo 'Run as a regular user in the root of a trusted Git worktree' >&2
  exit 1
fi
helper="$1"
shift
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_PREFIX
unset GIT_LITERAL_PATHSPECS GIT_GLOB_PATHSPECS GIT_NOGLOB_PATHSPECS GIT_ICASE_PATHSPECS
inventory() {
  git --no-optional-locks -c core.fsmonitor=false ls-files --full-name -z "$@" -- \
    ':(glob)**/.env' ':(glob)**/.env.*' ':(glob)**/.dev.vars' ':(glob)**/.dev.vars.*' 2>/dev/null || {
      echo 'Failed to read the Git file inventory' >&2
      return 1
    }
  printf '\0'
}
{
  inventory --cached &&
    inventory --others --exclude-standard &&
    inventory --others --ignored --exclude-standard
} | "$helper" scan "$@" --project --git
