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
CI=1 bun run test:ui src/core src/waiting src/ipc src/terminal src/team || failed=1
echo "=== THE FILE"
browser --project=webkit --project=chromium ui/e2e/letters-held.spec.ts ui/e2e/payer-changed.spec.ts ui/e2e/persons-answer.spec.ts || failed=1
# The next run empties the folder of the pictures.
find . -path ./node_modules -prune -o -path ./frames -prune -o \( -name 'letters-held-*.png' -o -name 'payer-changed-*.png' -o -name 'persons-answer-*.png' \) -print | while read -r shot; do
  case $shot in *webkit*) by=webkit ;; *) by=chromium ;; esac
  cp "$shot" "frames/$by-$(basename "$shot")"
done
ls frames
echo "=== THE NEIGHBOURS"
browser --project=webkit --project=chromium ui/e2e/waiting.spec.ts ui/e2e/raised.spec.ts ui/e2e/notice-press.spec.ts ui/e2e/owner-pages-empty.spec.ts ui/e2e/team-tasks.spec.ts ui/e2e/team.spec.ts ui/e2e/not-done.spec.ts ui/e2e/payer-unknown.spec.ts || failed=1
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
half "it leads to no account" $L '#${accountSettingsId(account.account_id)}' '#${accountSettingsId("")}' "the account in the settings" 4 "$which"
half "it leads to another account of the program" $L '#${accountSettingsId(account.account_id)}' '#${accountSettingsId("01a254bc-f780-7004-8004-5eed00000008")}' "the account in the settings" 4 "$which"
H=ui/src/team/held-answer.ts
half "the page knows of a silence only with a letter" $H 'tab()?.payer_unanswered;' 'tab()?.letters_held?.id;' "beside the button" 4 "the line stands beside the button"
half "what came under the press counts as read" $H 'before ? before.read : read();' 'line();' $'no line was read\na cut line counts' 6 "is not taken for read"
half "a line counts at once" $H 'Math.max(drawn.at, seen) >= WARNING_STANDS_MS' 'Math.max(drawn.at, seen) >= 0' "only what had stood there" 5 "a key pressed as the line comes"
half "the person does not read what brings the answer" $H 'return text.payer(strings.terminal.role.lettersHeld.goOn);' 'return text.saved;' "what the person reads" 4 "waits for another payer"
half "a silence is told as another payer" $H 'if (held.paid_elsewhere)' 'if (held.id)' "what the person reads" 4 "is not taken for read"
W=ui/src/team/answer-way.ts
half "the words stay as they began" $W 'if (isGiven(now)) return text.given;' 'if (isGiven(now) && lost) return text.given;' "it has come" 2 "the words follow the answer"
half "what came before the reply is not looked at" $W 'if (isGiven(now)) return text.given;' 'if (isGiven(now) && now !== older) return text.given;' "it has come" 2 "came before the reply"
half "the card made anew takes the answer for a stale draft" ui/src/team/ProposalCard.tsx '!props.pending() && isStale(' 'isStale(' "nothing else has changed the round" 1 "opens again once the core has replied"
half "the line leaves no place" ui/src/team/HeldAnswerLine.tsx 'props.held.line() || props.held.placed()' 'props.held.line()' "the button stays" 1 "the line goes under a finger"
half "the person's own answer counts as somebody else's" ui/src/waiting/waiting.ts 'if (answers.answering(id)) return false;' 'if (answers.answering(id) && !answers.sending(id)) return false;' "closed in the project" 1 "closes the question for nobody else"
half "the note's field is emptied whatever it holds" ui/src/team/TaskParts.tsx 'if (field?.value === typed) field.value' 'if (field) field.value' "typed since then" 1 "takes from the field only"
half "any line that is drawn counts as whole" ui/src/team/line-view.ts 'from = isWhole(line) ?' 'from = line.isConnected ?' "a cut line counts" 2 "is not on the screen as a whole"
half "the choice brings nothing into view" ui/src/team/ProposalCard.tsx 'if (held.line())' 'if (!held.line())' "at the edge" 1 "ends at the edge of the screen"
half "typing brings nothing into view" ui/src/team/TaskParts.tsx 'if (held.line()) showWithButton' 'if (!held.line()) showWithButton' "both in sight" 1 "the line stands beside the button"
half "only the line comes into view" ui/src/team/line-view.ts '[document.getElementById(lineId), button]' '[document.getElementById(lineId)]' "both in sight" 1 "the line stands beside the button"
exit "$failed"
