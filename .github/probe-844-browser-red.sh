#!/usr/bin/env bash
set -euo pipefail

restore() {
  git restore -- ui/src/core/BranchPicker.tsx ui/src/core/branch-choice.ts ui/src/core/branch-picker.css
}
trap restore EXIT

red() {
  local mutation=$1 case_name=$2
  local log="$RUNNER_TEMP/$mutation.log"
  echo "::group::Remove $mutation, require $case_name to fail"
  restore || return 1
  node .github/probe-844-mutate.mjs "$mutation" || return 1
  bun run build || return 1
  if bun run e2e:browser --project="$PLAYWRIGHT_PROJECT" --workers=1 --retries=0 \
    --reporter=list ui/e2e/project-branches.spec.ts -g "$case_name" 2>&1 | tee "$log"; then
    echo "The mutated case passed"
    return 1
  fi
  grep -E "✘.*$case_name" "$log" || return 1
  if [[ $mutation == failed-fetch-ui ]]; then
    grep -F 'Ветка refused не загружена' "$log" || return 1
  fi
  if [[ $mutation == position-threshold || $mutation == position-waits-for-rows ]]; then
    grep -F 'popup is above before the first answer' "$log" || return 1
  fi
  if [[ $mutation == position-centering ]]; then
    grep -F 'opening leaves the form in place' "$log" || return 1
  fi
  echo "::endgroup::"
}

status=0
if [[ $PLAYWRIGHT_PROJECT = chromium ]]; then
  red old-core 'a core without project_branches keeps the target input' || status=1
  red local-not-found 'a deleted local target and a vanished local choice say branch not found' || status=1
  red row-limit-copy 'a branch response capped at two hundred points to search' || status=1
  red remote-limit-copy 'a partial remote answer names that remote without suggesting search' || status=1
  red touch-scroll 'a finger scrolls the branch rows while search stays in view' || status=1
else
  red failed-fetch-ui 'branch picker keeps the target through a refused fetch and saves the chosen remote' || status=1
  red position-threshold 'the desktop branch menu uses the space above without scrolling the form' || status=1
  red position-centering 'the desktop branch menu uses the space above without scrolling the form' || status=1
  red position-waits-for-rows 'the desktop branch menu uses the space above without scrolling the form' || status=1
fi
exit "$status"
