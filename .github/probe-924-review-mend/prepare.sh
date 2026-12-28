#!/usr/bin/env bash
set -euo pipefail

if [[ $1 == red ]]; then
  base=a8f38325364669a84b60a997c76dc2ccf2841b58
  git fetch --depth=1 origin "$base"
  mapfile -t changed < <(git diff --name-only "$base" HEAD -- ui/src)
  git restore --source="$base" --staged --worktree -- "${changed[@]}"
fi
