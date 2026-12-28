#!/usr/bin/env bash
set -euo pipefail

case "$1" in
  with-product)
    exit 0
    ;;
  broad-stop-filter)
    base=787cdfd185416dc7079e97c19aabed51ecd67c6a
    ;;
  old-product-idle)
    base=8108063e0d8ff0b219a0c4f694aee61236f90fc3
    ;;
  *) exit 2 ;;
esac

git fetch --depth=1 origin "$base"
git restore --source="$base" --worktree -- \
  crates/ade-core/src/agents/claude.rs \
  crates/ade-core/src/agents/claude/limit_stop.rs \
  crates/ade-core/src/agents/waits.rs \
  crates/ade-core/src/pty/mod.rs \
  crates/ade-core/src/store/claude.rs \
  crates/ade-core/src/store/undated_limits.rs
