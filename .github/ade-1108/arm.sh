#!/usr/bin/env bash
# Makes the tree of one arm in the checkout: arm.sh <joined|head|switch|old-...>
# joined: the joined commit itself. head: the same with the mend of the reserve and its cases.
# old-reserve: these cases without the mend. switch: head with switches that turn one check off at a time.
# old-...: cases of the card on the product code from before their mend, on the card's own base.
set -euo pipefail
own=$(cd "$(dirname "$0")" && pwd)
joined=fd5f69fd5fad83cbe0920abc76d9c8e9e6a2990c
base=87e3ddbe3e3619ac6d27ed4262cd23a2b731cef3
case $1 in
  joined) base=$joined patches='' tree=9273b970aae47eb5b2c0bad20efd152da04eafed ;;
  head) base=$joined patches=reserve tree=423507f5ea7f82bbfa2f46cd7663f63a8d99f045 ;;
  old-reserve) base=$joined patches=old-reserve tree=94234b90e8e273d01eecf90544ac3e2e31c3fda5 ;;
  switch) base=$joined patches='reserve switch' tree=3e23d0952836375e04aa3edf16de21a1b67692ed ;;
  old-agents) patches=old-agents tree=d445ae331232110e649c641767c7ae30de682b57 ;;
  old-press) patches=old-press tree=3cde06ef442bdc2ef4a6df7e564634b448ee5aae ;;
  old-itself) patches=old-itself tree=1cf3c1ece2ebb90e7c53a2a203de4eb70eb7e8ac ;;
  old-tab) patches=old-tab tree=95a4db1231551ed0d09409bbd4dab573132b7bc0 ;;
  old-restore) patches=old-restore tree=24cebd0e276b083577414e198b23178d8014a5b6 ;;
  old-person) patches=old-person tree=141f78128951307fa8f884965e1d406991159b87 ;;
  old-first) patches=old-first tree=4628691f9a2fc9c5438d355a5fe38bd3be6fada8 ;;
  old-line) patches=old-line tree=2d424ad1cfc358c33ab65e5869d8b48e16e02fd0 ;;
  old-notice) patches=old-notice tree=2d88b26c73491f80a31770c1859e0d51f0741a3d ;;
  *) echo "::error::no such arm: $1"; exit 2 ;;
esac
git cat-file -e "$base^{commit}" 2> /dev/null || git fetch -q --depth=1 origin "$base"
git reset -q --hard
git checkout -q --detach "$base"
for patch in $patches; do git apply --index --whitespace=nowarn "$own/$patch.patch"; done
[ "$(git write-tree)" = "$tree" ] || { echo "::error::another tree: $(git write-tree)"; exit 1; }
echo "ARM $1: base $base, tree $tree"
