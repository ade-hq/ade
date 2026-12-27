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
echo "=== HALF the letter does not say why"
sed -i 's/return delivery.kept$/return delivery.kept \&\& false/' ui/src/team/TaskParts.tsx; git diff -U0 -- ui/src | grep '^[-+@]'
CI=1 bun run test:ui src/team/kept-letter.test.ts > run.log 2>&1
if [ "$(plain | grep -cE '^ +Tests +1 failed')" = 1 ] && plain | grep -qF '+ ждёт: работа агента' || plain | grep -qF 'to be '"'"'ждёт: работа агента'; then echo "HALF RED: the case fell on the named words"; else echo "HALF PROVES NOTHING"; plain | tail -40; failed=1; fi
git checkout -q HEAD -- ui/src
echo "=== THE FILE"
browser --project=webkit --project=chromium ui/e2e/letters-held.spec.ts ui/e2e/payer-changed.spec.ts || failed=1
# The next run empties the folder of the pictures.
find . -path ./node_modules -prune -o -path ./frames -prune -o \( -name 'letters-held-*.png' -o -name 'payer-changed-*.png' \) -print | while read -r shot; do
  case $shot in *webkit*) by=webkit ;; *) by=chromium ;; esac
  cp "$shot" "frames/$by-$(basename "$shot")"
done
ls frames
echo "=== THE NEIGHBOURS"
browser --project=webkit --project=chromium ui/e2e/limit-reset.spec.ts ui/e2e/limit-room.spec.ts ui/e2e/payer-unknown.spec.ts ui/e2e/agent-hook-status.spec.ts || failed=1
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
half "the line has no stop" $L '          <RoleAction
            label={props.stop.label}' '          <RoleAction
            label={`${props.stop.label}?`}' "the stop button on the line" 8 "offers to go on and to stop"
half "the line does not say that letters wait" ui/src/core/letters-held.ts 'return `${why()} ${text.wait}`;' 'return why();' "toHaveText(text[kind])" 8 "offers to go on and to stop"
half "the press names nothing that was shown" $L 'terminal_id: terminal.id, id }' 'terminal_id: terminal.id, id: "" }' "toContainEqual" 8 "offers to go on and to stop"
half "a refused press says nothing" $L 'setFailed(id);' 'setFailed(undefined);' "toContainText(words.ru.failed)" 1 "a refused press"
half "a held Enter goes on pressing" $L '            element.addEventListener("keydown", dropRepeatedEnter, true);' '            void dropRepeatedEnter;' "a press for another payer" 1 "a held Enter"
half "a press answers for whoever pays at its end" $L 'const other = seen !== undefined && seen !== id;' 'const other = false;' "a press for another payer" 1 "a held Space"
W=ui/src/waiting/agent-wait.ts
half "the row does not say why" $W 'if (wait.reason === "payer_changed") return heldLine(wait, client);' '' "toContainText(text.why)" 2 "the list says once"
half "the project does not say why" $W 'return keptLetter(wait) || wait.reason === "payer_changed"' 'return keptLetter(wait)' "toContainText(text.why)" 2 "the list says once"
D=ui/src/core/waits-for-decision.ts
half "silence waits for a decision too" $D '!!terminal.letters_held?.paid_elsewhere' '!!terminal.letters_held' "the state with silence" 1 "in yellow"
half "an agent at work waits for a decision too" $D '  terminal.agent?.state === "waiting_input" &&
' '' "the state with at work with a key" 1 "in yellow"
half "an agent that waits is called free" ui/src/core/RoleTabHeader.tsx '  if (waitsForDecision(terminal)) return text.waitsForDecision;
' '' "the state with a key" 1 "in yellow"
half "the state is not yellow" ui/src/core/core.css ', [data-state="waiting_decision"]' '' "the colour with a key" 1 "in yellow"
half "silence says it too" $L 'if (!waitsForDecision(props.terminal)) return undefined;' 'waitsForDecision(props.terminal);' "silence with a command" 2 "after its own work"
half "it is said without a command" $L 'return kind && (kind' 'return (kind' "without a command" 2 "after its own work"
half "other work is called a command" $L 'kind === "command" ?' 'kind !== undefined ?' "other work of its own" 2 "after its own work"
half "the line does not say it" $L '<Show when={ownWork()}> {ownWork()}</Show>' '' "other work of its own" 2 "after its own work"
echo "=== HALF the roster's dot does not go by the decision"
sed -i 's/terminal.waits || waitsForDecision(terminal)/terminal.waits/' ui/src/core/CoreRoster.tsx; git diff -U0 -- ui/src | grep '^[-+@]'
CI=1 bun run test:ui src/core/waits-for-decision.test.ts > run.log 2>&1
if [ "$(plain | grep -cE '^ +Tests +1 failed')" = 1 ] && plain | grep -qE '^ *[+] +"muted"'; then echo "HALF RED: the case fell on the named words"; else echo "HALF PROVES NOTHING"; plain | tail -60; failed=1; fi
git checkout -q HEAD -- ui/src
exit "$failed"
