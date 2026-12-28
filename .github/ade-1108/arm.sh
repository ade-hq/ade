#!/usr/bin/env bash
# Makes the tree of one arm in the checkout: arm.sh <head|switch|old-...>
# head: the integrated commit itself. switch: the same with switches that turn one check off at a time.
# old-reserve: its parent, which has the cases of the start reserve and not their mend.
# old-...: cases of the card on the product code from before their mend, on the card's own base.
set -euo pipefail
own=$(cd "$(dirname "$0")" && pwd)
head=b9b7c53e5d7265ef0ef55e441433f5d8d1b47f7c
reserve=0e9ee59be951db42036e43dc60a341ee16c10a7e
base=87e3ddbe3e3619ac6d27ed4262cd23a2b731cef3
case $1 in
  head) base=$head patches='' tree=258a86158a6016a56bbce377998584e4a434c99b ;;
  old-reserve) base=$reserve patches='' tree=c4c74bec89e9e108da06e3e4c939e6209335918d ;;
  switch) base=$head patches=switch tree=1afc08044319fdb3f5c2cb79e86befebb6dc6de2 ;;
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
