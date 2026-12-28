#!/usr/bin/env bash
set -euo pipefail

case "$1" in
  with-product)
    base=
    ;;
  old-product)
    base=8108063e0d8ff0b219a0c4f694aee61236f90fc3
    ;;
  *) exit 2 ;;
esac

if [[ -n $base ]]; then
git fetch --depth=1 origin "$base"
git restore --source="$base" --worktree -- \
  crates/ade-core/src/agents/claude.rs \
  crates/ade-core/src/agents/claude/limit_stop.rs \
  crates/ade-core/src/agents/waits.rs \
  crates/ade-core/src/pty/mod.rs \
  crates/ade-core/src/store/claude.rs \
  crates/ade-core/src/store/undated_limits.rs
fi
git apply .github/probes/ade-1088-idle-comparison/writer.patch
