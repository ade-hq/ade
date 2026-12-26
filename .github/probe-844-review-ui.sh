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

if [[ $PLAYWRIGHT_PROJECT == chromium ]]; then
  red save-local 'long branch names retain distinct endings in phone rows and in the field' 856
else
  red popup-bounds 'strictness and new worktree keep the picker in bounds and send the chosen branch' 980
fi
