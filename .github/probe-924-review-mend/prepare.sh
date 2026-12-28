#!/usr/bin/env bash
set -euo pipefail

if [[ $1 == red ]]; then
  base=a8f38325364669a84b60a997c76dc2ccf2841b58
  cases=b9b99e0ca9df316139dd4c0dcd5e47f1b746f1ef
  git fetch --depth=1 origin "$base" "$cases"
  mapfile -t changed < <(git diff --name-only "$base" HEAD -- crates ui docs contracts)
  git restore --source="$base" --staged --worktree -- "${changed[@]}"
  git restore --source="$cases" --staged --worktree -- \
    crates/ade-core/src/ipc/control/tests/account_plan/key_sign_in.rs \
    ui/e2e/notice-press.spec.ts ui/e2e/waiting.spec.ts ui/e2e/roster-start.spec.ts
fi
