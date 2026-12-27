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
echo "=== UNIT"
CI=1 bun run test:ui src/core src/terminal || failed=1
echo "=== THE FILES"
browser --project=webkit --project=chromium ui/e2e/letters-held.spec.ts ui/e2e/payer-changed.spec.ts || failed=1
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
  bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
  browser --project=webkit --project=chromium ui/e2e/letters-held.spec.ts ui/e2e/payer-changed.spec.ts -g "$7"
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
half "any key begins a press" $L '!["Enter", " "].includes(event.key)' '![event.key].includes(event.key)' "a press for another payer" 1 "another key during a press"
half "a late refusal takes the next press back" $L '      if (pressed() !== id) return;
' '' "the press that is on its way" 1 "a late refusal"
half "a held Enter goes on pressing" $L '            element.addEventListener("keydown", dropRepeatedEnter, true);' '            void dropRepeatedEnter;' "a press for another payer" 1 "a held Enter"
half "a press answers for whoever pays at its end" $L 'const other = seen !== undefined && seen !== id;' 'const other = false;' "a press for another payer" 1 "a held Space"
exit "$failed"
