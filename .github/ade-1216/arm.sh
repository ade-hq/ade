#!/usr/bin/env bash
# ADE-1216 probe: makes the tree of one arm. `head` is the checkout as it is; `red` is the same
# tree with the linked-home rule removed.
set -euo pipefail
file=crates/ade-core/src/pty/lifecycle/worktree_sandbox.rs
removed='recorded.filter(|_| false) == Some(owner)'
case ${1:?arm} in
head)
  grep -qF 'if recorded == Some(owner) && owner.is_absolute()' "$file"
  ;;
red)
  sed -i 's/if recorded == Some(owner) && owner\.is_absolute()/if recorded.filter(|_| false) == Some(owner) \&\& owner.is_absolute()/' "$file"
  grep -qF "$removed" "$file"
  ;;
*)
  echo "Unknown arm: $1" >&2
  exit 2
  ;;
esac
