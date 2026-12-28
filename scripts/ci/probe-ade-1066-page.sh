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
browser --project=webkit --project=chromium ui/e2e/letters-held.spec.ts ui/e2e/payer-changed.spec.ts ui/e2e/persons-answer.spec.ts || failed=1
# The next run empties the folder of the pictures.
find . -path ./node_modules -prune -o -path ./frames -prune -o \( -name 'letters-held-*.png' -o -name 'payer-changed-*.png' -o -name 'persons-answer-*.png' \) -print | while read -r shot; do
  case $shot in *webkit*) by=webkit ;; *) by=chromium ;; esac
  cp "$shot" "frames/$by-$(basename "$shot")"
done
ls frames
# half <what> <file> <old> <new> <words of the failure> <at least> <which>: every case that falls falls on these words.
half() {
  python3 - "$2" "$3" "$4" <<'PY' || exit 1
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8").write(text.replace(old, new))
PY
  echo "=== HALF $1"; git diff -U0 -- ui/src | grep '^[-+@]'
  [ -n "${DRY:-}" ] && { git checkout -q HEAD -- ui/src; return; }
  bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
  browser --project=webkit --project=chromium ui/e2e/letters-held.spec.ts ui/e2e/persons-answer.spec.ts -g "$7"
  local fell on
  fell=$(plain | sed -nE 's/^ +([0-9]+) failed.*/\1/p' | tail -1)
  # Words of a message stand in the error, and may stand in the quoted line too.
  on=$(plain | grep -E '^ +Error:' | grep -cF "$5")
  [ "$on" = 0 ] && on=$(plain | grep -E '^ +> +[0-9]+ [|]' | grep -cF "$5")
  echo "fell: ${fell:-0}, on the named words: $on"
  if [ "${fell:-0}" -ge "$6" ] && [ "$on" = "$fell" ]; then
    echo "HALF RED: ${fell} fell, all on the named words"
  else
    echo "HALF PROVES NOTHING"; failed=1
  fi
  git checkout -q HEAD -- ui/src
}
L=ui/src/core/LettersHeldLine.tsx
which="leads to the sign-in"
H=ui/src/team/held-answer.ts
W=ui/src/team/answer-way.ts
half "typing brings nothing into view" ui/src/team/TaskParts.tsx 'if (held.line()) showWithButton' 'if (!held.line()) showWithButton' "both in sight" 1 "the line stands beside the button"
half "only the line comes into view" ui/src/team/line-view.ts 'of [line, button])' 'of [line])' "both in sight" 1 "the line stands beside the button"
half "the button comes into view also where they do not fit" ui/src/team/line-view.ts 'if (height > room) return;' 'if (height < 0) return;' "the typed line is in sight" 1 "stays in sight over a phone"
half "nothing is left below for a phone's bar" ui/src/team/team.css 'scroll-margin-block-end: var(--space-4);' 'scroll-margin-block-end: 0;' "the usual gap below" 2 "ends at the edge of the screen"
exit "$failed"
