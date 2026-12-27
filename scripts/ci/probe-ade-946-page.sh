#!/usr/bin/env bash
# Probe for the page of ADE-946, on its own branch only.
set -uo pipefail
failed=0
broken=0
C=ui/e2e/account-choice.spec.ts
E=ui/src/accounts/AccountPlanEditor.tsx
A=ui/src/accounts/account-choice.ts
X=ui/src/accounts/extra-charges.ts
P=ui/src/accounts/AccountPlanStatus.tsx
N=ui/src/accounts/empty-project-plan.ts
U=ui/src/accounts/account-choice.test.ts
R=ui/src/accounts/AccountChoiceRow.tsx
K=ui/src/accounts/account-plan.css
Q=ui/e2e/payer-unknown.spec.ts
B=ui/src/core/approvals.ts
# change <file> <text that stands there once> <what stands there instead>
change() {
  python3 -c '
import sys
name, old, new = sys.argv[1:]
text = open(name, encoding="utf8").read()
assert text.count(old) == 1, (text.count(old), old)
open(name, "w", encoding="utf8").write(text.replace(old, new))
' "$1" "$2" "$3" || exit 1
}
browser() {
  bun run e2e:browser --project=chromium --workers="$(nproc)" --retries=0 --reporter=list "$@" > run.log 2>&1
  local status=$?; echo "exit $status"
  sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "^ +(✓|✘|x|ok|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +Expected|^ +Received|^ +> +[0-9]+ [|]" | cut -c1-900 | head -150
  return $status
}
half() {
  echo "=== HALF $1"; git diff -U0 -- ui | grep -a "^[-+@]"; shift
  bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
  browser "$@"
  if grep -aqE "^ +(✘|x) " run.log; then echo "HALF RED: a case ran and fell"; else echo "HALF PROVES NOTHING: no case fell"; broken=1; fi
  git checkout -q HEAD -- ui
}
unithalf() {
  echo "=== UNIT HALF $1"; git diff -U0 -- ui | grep -a "^[-+@]"; shift
  bun run test:ui "$@" 2>&1 | sed -E 's/\x1b\[[0-9;]*m//g' > unit.log
  grep -aE "FAIL|AssertionError|Tests |^ +[-+] " unit.log | cut -c1-300 | head -60
  if grep -aqE "^ +Tests +[0-9]+ failed" unit.log; then echo "HALF RED: a case ran and fell"; else echo "HALF PROVES NOTHING: no case fell"; broken=1; fi
  git checkout -q HEAD -- ui
}
case $PART in
requests)
  browser $Q ui/e2e/approvals.spec.ts ui/e2e/approval-letter.spec.ts $C || failed=1
  bun run test:ui 2>&1 | sed -E 's/\x1b\[[0-9;]*m//g' > unit.log
  grep -aE "FAIL|AssertionError|Tests |Test Files |^ +[-+] " unit.log | cut -c1-300 | head -80
  grep -aqE "^ +Tests +[0-9]+ passed" unit.log || failed=1 ;;
half-button)
  change $B '    approval.reasons.includes("payer_unknown") ||
' ""
  unithalf "the button stands beside payer_unknown" ui/src/core/approvals.test.ts
  change $B '    approval.reasons.includes("payer_unknown") ||
' ""
  half "the button stands beside payer_unknown" --grep="no permission for the project" $Q ;;
half-partial)
  change $E "unsure().every((roleId)" "unsure().some((roleId)"
  half "the editor speaks after the first answer" --grep="who leaves is not said in part" $C ;;
frames)
  for width in 390 1200; do
    [ $width = 390 ] || change $Q "width: 390, height: 844" "width: 1200, height: 900"
    browser --grep="no permission for the project" $Q || failed=1
    mkdir -p frames
    for one in $(find artifacts/browser -name 'payer-unknown-*.png'); do cp "$one" "frames/$width-$(basename "$one")"; done
  done
  ls -l frames; [ "$(ls frames | wc -l)" = 4 ] || failed=1 ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
[ "$broken" = 0 ] || failed=1
exit "$failed"
