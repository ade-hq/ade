#!/usr/bin/env bash
# Probe for the line of held letters (ADE-1066), on its own branch only.
set -uo pipefail
failed=0
mkdir -p frames
plain() { sed -E 's/\x1b\[[0-9;]*m//g' run.log; }
browser() {
  bun run e2e:browser --retries=0 --reporter=list "$@" > run.log 2>&1
  local status=$?
  echo "exit $status"
  plain | grep -aE "^ +(✓|✘|x|ok|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +Expected|^ +Received|^ +> +[0-9]+ [|]" | cut -c1-600 | head -160
  return $status
}
echo "=== THE FILE"
browser --project=webkit --project=chromium ui/e2e/letters-held.spec.ts ui/e2e/persons-answer.spec.ts || failed=1
# The next run empties the folder of the pictures.
find . -path ./node_modules -prune -o -path ./frames -prune -o \( -name 'letters-held-*.png' -o -name 'payer-changed-*.png' -o -name 'persons-answer-*.png' \) -print | while read -r shot; do
  case $shot in *webkit*) by=webkit ;; *) by=chromium ;; esac
  cp "$shot" "frames/$by-$(basename "$shot")"
done
ls frames
echo "=== UNITS"
units() { bun run test:ui src/team/held-answer.test.ts src/team/line-view.test.ts > run.log 2>&1; }
bun run test:ui > run.log 2>&1 || failed=1
plain | grep -aE "Test Files|^ +Tests |FAIL|AssertionError" | cut -c1-300 | head -40
REVIEWED=8afb2989a67a8f352b4cd2e1e3f8f18702a0a74e
T=ui/src/team
change() {
  python3 - "$1" "$2" "$3" <<'PY' || exit 1
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
}
judge() { # <words> <how many> <fell> <on the words>
  echo "fell: ${3:-0} of $2, on the named words: $4"
  if [ "${3:-0}" = "$2" ] && [ "$4" = "$2" ]; then echo "HALF RED: $2 fell, all on the named words"
  else echo "HALF PROVES NOTHING"; failed=1; fi
  git checkout -q HEAD -- ui/src
}
# pages <what> <words> <how many> <which>: with what is changed now, so many of these cases fall, on these words.
pages() {
  echo "=== HALF $1"; git diff -U0 -- ui/src | grep '^[-+@]' | head -60
  [ -n "${DRY:-}" ] && { git checkout -q HEAD -- ui/src; return; }
  bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
  browser --project=webkit --project=chromium ui/e2e/persons-answer.spec.ts -g "$4"
  judge "$2" "$3" "$(plain | sed -nE 's/^ +([0-9]+) failed.*/\1/p' | tail -1)" "$(plain | grep -E '^ +Error:' | grep -cF "$2")"
}
# unit <what> <words>: the same for one of the unit cases.
unit() {
  echo "=== UNIT HALF $1"; git diff -U0 -- ui/src | grep '^[-+@]'
  [ -n "${DRY:-}" ] && { git checkout -q HEAD -- ui/src; return; }
  units
  # GitHub's annotation repeats the line of each failure.
  plain | grep -a "^AssertionError" | sort -u | cut -c1-300
  judge "$2" 1 "$(plain | sed -nE 's/^ +Tests +([0-9]+) failed.*/\1/p' | tail -1)" "$(plain | grep -a '^AssertionError' | sort -u | grep -cF "$2")"
}
older() {
  git cat-file -e "$REVIEWED^{commit}" 2>/dev/null || git fetch -q --depth=1 origin "$REVIEWED" || exit 1
  git checkout -q "$REVIEWED" -- $T/held-answer.ts $T/line-view.ts $T/TaskParts.tsx $T/ProposalCard.tsx || exit 1
  git reset -q
}
row() { change $T/line-view.ts 'return through(box.top, box.bottom).every((y) =>' 'return [box.top + 2, box.bottom - 2].every((y) =>'; }
row; pages "the middle row is not looked at" "a covered line counts" 4 "strip over its middle"
row; unit "the middle row is not looked at" "a strip"
exit "$failed"
