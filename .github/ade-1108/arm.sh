#!/usr/bin/env bash
# Makes the tree of one arm in the checkout: arm.sh <head|switch|old-...>
# head: the card. switch: the card with switches that turn one of its checks off at a time.
# old-...: cases of the card on the product code from before their mend.
set -euo pipefail
own=$(cd "$(dirname "$0")" && pwd)
base=87e3ddbe3e3619ac6d27ed4262cd23a2b731cef3
case $1 in
  head) patches=(head) tree=efe0d9b6dc82cbce50e1c1cd03e812920e037b2a ;;
  switch) patches=(head switch) tree=290ded414381c4b3d0f7c8fab8348b5755378aa0 ;;
  old-agents) patches=(old-agents) tree=d445ae331232110e649c641767c7ae30de682b57 ;;
  old-press) patches=(old-press) tree=3cde06ef442bdc2ef4a6df7e564634b448ee5aae ;;
  old-itself) patches=(old-itself) tree=1cf3c1ece2ebb90e7c53a2a203de4eb70eb7e8ac ;;
  old-tab) patches=(old-tab) tree=95a4db1231551ed0d09409bbd4dab573132b7bc0 ;;
  old-restore) patches=(old-restore) tree=24cebd0e276b083577414e198b23178d8014a5b6 ;;
  old-person) patches=(old-person) tree=141f78128951307fa8f884965e1d406991159b87 ;;
  *) echo "::error::no such arm: $1"; exit 2 ;;
esac
git cat-file -e "$base^{commit}" 2> /dev/null || git fetch -q --depth=1 origin "$base"
git reset -q --hard
git checkout -q --detach "$base"
for patch in "${patches[@]}"; do git apply --index --whitespace=nowarn "$own/$patch.patch"; done
[ "$(git write-tree)" = "$tree" ] || { echo "::error::another tree: $(git write-tree)"; exit 1; }
echo "ARM $1: base $base, tree $tree"
