#!/usr/bin/env bash
set -euo pipefail

paths=(ui/src/core/BranchPicker.tsx ui/src/core/BranchLabel.tsx ui/src/core/branch-picker.css ui/src/core/WorktreePanel.tsx ui/src/overview/MergePolicy.tsx ui/src/overview/StrictnessCard.tsx)
restore() { git restore -- "${paths[@]}"; }
trap restore EXIT

red() {
  local mutation=$1 name=$2 evidence=$3
  local log="$RUNNER_TEMP/$mutation.log"
  echo "::group::Remove $mutation, require $name to fail"
  restore || return 1
  node .github/probe-844-review-ui.mjs "$mutation" || return 1
  bun run build || return 1
  if bun run e2e:browser --project="$PLAYWRIGHT_PROJECT" --workers=1 --retries=0     --reporter=list ui/e2e/project-branches.spec.ts -g "$name" 2>&1 | tee "$log"; then
    echo "The mutated case passed"
    return 1
  fi
  grep -E "✘.*$name" "$log" || return 1
  grep -F "$evidence" "$log" || return 1
  echo "::endgroup::"
}

status=0
forms='strictness and new worktree keep the picker in bounds and send the chosen branch'
refresh='refresh keeps the focused search and remote warnings in the open list'
long='long branch names retain distinct endings in phone rows and in the field'
if [[ $PLAYWRIGHT_PROJECT == chromium ]]; then
  red reopen 'reopening after a completed search starts the phone list at its catalogue' 'toBeInViewport' || status=1
  red stale-search 'a search reply for old text does not replace the current rows' 'toBeVisible' || status=1
  red gone-after-search 'the gone target notice survives a search reply and Escape' 'этой ветки больше нет' || status=1
  red read-event 'the branch list shows local rows before a remote update arrives' 'remote-only' || status=1
  red warning-pin "$refresh" 'silent не ответил' || status=1
  red suffix "$long" 'branch-label' || status=1
  red require-pushed 'a pushed hand-in offers remote targets only' 'only-here' || status=1
  red save-local "$long" 'remote' || status=1
else
  red refresh-focus "$refresh" 'Обновить' || status=1
  red popup-bounds "$forms" 'toBe(true)' || status=1
  red strictness-reset "$forms" 'release' || status=1
  red worktree-ref "$forms" 'refs/remotes/gitlab/release' || status=1
  red strictness-name "$forms" 'release' || status=1
fi
exit "$status"
