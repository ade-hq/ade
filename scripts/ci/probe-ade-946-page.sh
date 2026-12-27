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
halves-wait)
  change $R "        (!window || (gate.gate.window ?? window) === window) &&
" ""
  change $E "(dirty() ? preview.result()?.limits : saved()?.limits)?.find(" "(dirty() ? (preview.result()?.limits ?? saved()?.limits) : saved()?.limits)?.find("
  half "r16 B3: the saved limits beside a draft, and no look at the window" --grep="shows no older answer" $C
  change $E "    holdRows();
" ""
  half "r15 B4: the height" --grep="shows no older answer" $C
  change $K "  align-content: start;
" ""
  half "PM, nothing jumps: the lines of a held row" --grep="shows no older answer" $C
  change $E "known={known(row.id)}" "known={status(row.id)}"
  half "PM, nothing jumps: the ceiling goes with the older answer" --grep="shows no older answer" $C
  ;;
halves-rest)
  change $N '...(plan.accounts === "all"' '...(plan.accounts === ("no" as never)'
  half "r15 B5: the overview" --grep="connected later" $C
  change $E "      if (waits) return;" "      if (waits || !waits) return;"
  half "the height is let go after the answer" --grep="an edited limit shows" $C
  ;;
halves-count)
  A=ui/src/accounts/account-choice.ts
  change $A 'kind === "subscription" && reportedKind(sign_in) === "subscription",' 'kind === "subscription" && !!sign_in,'
  unithalf "a paid key counts too" $U
  change $A "words.choice.few(checked, all, token, programs, all - of)" "words.choice.few(checked, of, token, programs)"
  unithalf "possible does not count" $U
  ;;
narrow)
  sed -i 's/await openCore(page, 1200, {/await openCore(page, 390, {/' ui/e2e/new-project.spec.ts
  sed -i 's/scene.size ?? { width: 1200, height: 900 }/scene.size ?? { width: 390, height: 844 }/' $C
  sed -i 's/setViewportSize({ width: 1200, height: 900 })/setViewportSize({ width: 390, height: 844 })/' ui/e2e/add-role.spec.ts
  browser --grep="$FRAMES" $C ui/e2e/new-project.spec.ts ui/e2e/add-role.spec.ts || failed=1 ;;
wide) browser --grep="$FRAMES" $C ui/e2e/new-project.spec.ts ui/e2e/add-role.spec.ts || failed=1 ;;
unit)
  bun run test:ui 2>&1 | sed -E 's/\x1b\[[0-9;]*m//g' > unit.log
  grep -aE "FAIL|AssertionError|Tests |Test Files |^ +[-+] " unit.log | cut -c1-300 | head -80
  grep -aqE "^ +Tests +[0-9]+ passed" unit.log || failed=1
  ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
[ "$broken" = 0 ] || failed=1
exit "$failed"
