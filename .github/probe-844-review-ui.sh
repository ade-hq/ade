#!/usr/bin/env bash
set -euo pipefail

paths=(ui/src/core/BranchPicker.tsx ui/src/core/BranchLabel.tsx ui/src/core/branch-picker.css ui/src/core/WorktreePanel.tsx ui/src/overview/MergePolicy.tsx ui/src/overview/StrictnessCard.tsx ui/src/shell/Dropdown.tsx)
restore() { git restore -- "${paths[@]}"; }
trap restore EXIT

red() {
  local mutation=$1 name=$2 line=$3
  local log="$RUNNER_TEMP/$PLAYWRIGHT_PROJECT-$mutation-$line.log"
  echo "::group::Remove $mutation, require $name to fail at line $line"
  restore || return 1
  node .github/probe-844-review-ui.mjs "$mutation" || return 1
  bun run build || return 1
  if bun run e2e:browser --project="$PLAYWRIGHT_PROJECT" --workers=1 --retries=0 \
    --reporter=list ui/e2e/project-branches.spec.ts -g "$name" 2>&1 | tee "$log"; then
    echo "The mutated case passed"
    return 1
  fi
  grep -E "✘.*$name" "$log" || return 1
  grep -E "at (.*\()?(/work/)?ui/e2e/project-branches.spec.ts:($line):" "$log" || return 1
  echo "::endgroup::"
}

status=0
forms='strictness and new worktree keep the picker in bounds and send the chosen branch'
refresh='refresh keeps the focused search and remote warnings in the open list'
long='long branch names retain distinct endings in phone rows and in the field'
if [[ $PLAYWRIGHT_PROJECT == chromium ]]; then
  red reopen 'reopening after a completed search starts the phone list at its catalogue' 547 || status=1
  red stale-search 'a search reply for old text does not replace the current rows' 580 || status=1
  red first-letter 'the first typed letter sends a branch search' 613 || status=1
  red worktree-default "new worktree uses the project branch before a choice is made" 1205 || status=1
  red gone-after-search 'the gone target notice survives a search reply and Escape' 649 || status=1
  red read-event 'the branch list shows local rows before a remote update arrives' 713 || status=1
  red warning-pin "$refresh" 778 || status=1
  red suffix "$long" 844 || status=1
  red require-pushed 'a pushed hand-in offers remote targets only' 898 || status=1
  red save-local "$long" 859 || status=1
else
  red field-render 'branch picker keeps the target' 282 || status=1
  red refresh-focus "$refresh" '790|791' || status=1
  red popup-bounds "$forms" 957 || status=1
  red strictness-reset "$forms" 1042 || status=1
  red worktree-ref "$forms" 998 || status=1
  red strictness-name "$forms" 1035 || status=1
  red empty-field 'strictness opens the empty add field without selecting the first branch' 1084 || status=1
  red repeat-enter 'strictness opens the empty add field without selecting the first branch' 1087 || status=1
  red empty-field 'new worktree without a default branch keeps its unpicked field empty' 1144 || status=1
fi
exit "$status"
