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
says() { sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "ASKED|WARNING|ARROW" | cut -c1-900; }
# The page tells which agents it asked the core about, in their order, and what stands after one answer.
prints() {
  change $C '          return void questions.push(() => reply([]));' '          return void ((document.documentElement.dataset.asked = `${document.documentElement.dataset.asked ?? ""} ${role_id}`), questions.push(() => reply([])));'
  change $C '  await expect(block).toContainText(`${work.label}.`);
  await expect(warning).toHaveCount(0);' '  await expect(block).toContainText(`${work.label}.`);
  console.log("ASKED", await page.evaluate(() => document.documentElement.dataset.asked), "TEAM", JSON.stringify(team.map(({ id, title }) => [id, title])));
  console.log("WARNING after one answer", JSON.stringify(await warning.allTextContents()));
  await expect(warning).toHaveCount(0);'
}
both() {
  change $C '    plan: list([row(work), row(key)]),
    accounts: [work, studio, key, other],
    working: [key, other],
    holdQuestions: true,' '    plan: list([row(work)]),
    accounts: [work, studio, key, other],
    working: [key, other],
    holdQuestions: true,'
}
G="who leaves is not said in part"
case $PART in
who-asks)
  bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
  echo "=== THE CASE OF THE HEAD"; browser --grep="$G" $C || failed=1
  echo "=== HALF the editor speaks after the first answer"
  change $E "unsure().every((roleId)" "unsure().some((roleId)"; git diff -U0 -- ui | grep -a "^[-+@]"
  bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
  if browser --grep="$G" $C; then echo "HALF PROVES NOTHING: no case fell"; failed=1; else echo "HALF RED"; fi ;;
*) echo "no such part: $PART"; failed=1 ;;
esac
exit "$failed"
