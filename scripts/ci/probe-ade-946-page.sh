#!/usr/bin/env bash
# Probe for the page of ADE-946, on its own branch only.
set -uo pipefail
failed=0
C=ui/e2e/account-choice.spec.ts
E=ui/src/accounts/AccountPlanEditor.tsx
A=ui/src/accounts/account-choice.ts
X=ui/src/accounts/extra-charges.ts
P=ui/src/accounts/AccountPlanStatus.tsx
N=ui/src/accounts/empty-project-plan.ts
U=ui/src/accounts/account-choice.test.ts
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
  sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "^ +(✓|✘|x|ok|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +Expected|^ +Received|^ +> +[0-9]+ [|]" | cut -c1-420 | head -150
  return $status
}
half() {
  echo "=== HALF $1"; git diff -U0 -- ui | grep -a "^[-+@]"; shift
  bun run build > build.log 2>&1 || { tail -30 build.log; exit 1; }
  browser "$@"; git checkout -q HEAD -- ui
}
unithalf() {
  echo "=== UNIT HALF $1"; git diff -U0 -- ui | grep -a "^[-+@]"; shift
  bun run test:ui "$@" 2>&1 | sed -E 's/\x1b\[[0-9;]*m//g' | grep -aE "FAIL|AssertionError|Tests |^ +[-+] " | cut -c1-300 | head -60
  git checkout -q HEAD -- ui
}
case $PART in
unit) bun run test:ui 2>&1 | tail -60; failed=${PIPESTATUS[0]} ;;
halves-units)
  change $A "(!choice.all || before.has(account.id) || !named(agent.roleId))" "(before.has(account.id) || !named(agent.roleId))"; unithalf "named by hand" $U
  change $A "!!one.is_default === main" "main"; unithalf "order" $U
  change $A "  !paidByKey(account) &&" ""; unithalf "key" $U
  change $A '  account.client !== "antigravity" &&' ""; unithalf "antigravity" $U
  change $A "  account.limit_ceiling_percent !== 0 &&" ""; unithalf "paused" $U
  change $A '  account.home.state === "ok" &&' ""; unithalf "folder" $U
  change $A "  !account.home.changed &&" ""; unithalf "another folder" $U
  change $A "pickable(account) && !held(account.id)" "pickable(account)"; unithalf "hold" $U
  change $A "filter(({ account }) => !notStopped(account.client))" "filter(({ account }) => !unmeasured(account))"; unithalf "never stopped" $U
  change $X '  sign_in.method === "oauth_token";' '  sign_in.method === "no such";'
  unithalf "token" $U ui/src/accounts/extra-charges.test.ts ui/src/core/launch-account.test.ts ui/src/wizard/creation.test.ts
  ;;
halves-one)
  change $E "const plan = legacy() ? null : (saved()?.plan ?? null);" "const plan = saved()?.plan ?? null;"
  half "r16 B1: the old list as a plan" $C
  change $E "    legacy()
      ? oldList().length > 1 && !!old()?.auto_move
      : !!saved()?.plan?.auto_move;" "    saved()?.plan?.auto_move ?? false;"
  half "r16 B1: whether it moves now" --grep="old project that moved" $C
  change $A "(!choice.all || before.has(account.id) || !named(agent.roleId))" "(before.has(account.id) || !named(agent.roleId))"
  half "r15 B2: named by hand" --grep="also where a person chose" $C
  change $E "dirty() && allNamed() ? agents() : []," "dirty() ? agents().filter(({ roleId }) => !roleId || !unsure().includes(roleId) || named()[roleId] !== undefined) : [],"
  half "r16 B2: said in part" --grep="in part while" $C
  change $E "rowOrder(choice().all && !now() ? [] : choice().order, accounts())" "rowOrder(choice().order, accounts())"
  half "r15 B3: the order" --grep="order in which adehq" $C
  ;;
halves-two)
  change $E "(dirty() ? preview.result()?.limits : saved()?.limits)?.find(" "(dirty() ? (preview.result()?.limits ?? saved()?.limits) : saved()?.limits)?.find("
  half "r16 B3: the saved limits beside a draft" --grep="shows no older answer" $C
  change $E "    holdRows();
" ""
  half "r15 B4: the height" --grep="shows no older answer" $C
  change $P "        plan && actions?.list()," "        undefined,"
  half "r15 B4: the accounts of before" --grep="accounts of before" $C
  change $E "() => arrived() && !action.running()," "() => arrived() && !untrack(action.running),"
  half "r16 B4: the save" --grep="answered with an error" $C
  change $N '...(plan.accounts === "all"' '...(plan.accounts === ("no" as never)'
  half "r15 B5: the overview" --grep="connected later" $C
  change $X '  sign_in.method === "oauth_token";' '  sign_in.method === "no such";'
  half "token" --grep="its token, extra|on a token and starts|tells a token from" $C ui/e2e/new-project.spec.ts ui/e2e/add-role.spec.ts
  ;;
narrow)
  sed -i 's/await openCore(page, 1200, {/await openCore(page, 390, {/' ui/e2e/new-project.spec.ts
  sed -i 's/scene.size ?? { width: 1200, height: 900 }/scene.size ?? { width: 390, height: 844 }/' $C
  sed -i 's/setViewportSize({ width: 1200, height: 900 })/setViewportSize({ width: 390, height: 844 })/' ui/e2e/add-role.spec.ts
  browser --grep="$FRAMES" $C ui/e2e/new-project.spec.ts ui/e2e/add-role.spec.ts ;;
wide) browser --grep="$FRAMES" $C ui/e2e/new-project.spec.ts ui/e2e/add-role.spec.ts || failed=1 ;;
esac
exit "$failed"
