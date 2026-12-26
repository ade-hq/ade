#!/usr/bin/env bash
# Probe for the case of the closed list of agents, on its own branch only.
set -uo pipefail
base=eeefc8d05edd0c178e4e3cca4f2c35a2ebfe5143
spec=ui/e2e/roster-start.spec.ts
name="open stopped rows read only one project plan"
cp $spec with.ts; git show $base:$spec > without.ts || exit 1
python3 - <<'P' || exit 1
for f in ("with.ts", "without.ts"):
    t = open(f).read()
    end = '    ).toEqual(["account.plan.get"]);\n  },\n);\n'
    assert t.count(end) == 1
    mark = "leftAt" if f == "with.ts" else "closedAt"
    open(f, "w").write(t.replace(end, end.replace("  },\n", f'    console.log("READS " + JSON.stringify(await reads({mark})));\n  }},\n', 1)))
P
round() { # <label> <spec> <rounds> <workers> <files and grep...>
  local label=$1 from=$2 rounds=$3 workers=$4 start=$SECONDS; shift 4
  cp "$from" $spec
  bash scripts/browser-e2e.sh --retries=0 --reporter=list --project=chromium --repeat-each="$rounds" --workers="$workers" "$@" > run.log 2>&1
  local status=$?
  echo "=== $label: exit $status, $((SECONDS - start)) s, $(grep -E '^ +[0-9]+ (failed|passed|flaky)' run.log | tr -s ' \n' ' ')"
  echo "case: green $(grep -c "✓.*$name" run.log), red $(grep -c "✘.*$name" run.log); others red: $(grep '✘' run.log | grep -vc "$name")"
  grep -E '^READS' run.log | sort | uniq -c
  grep -oE "roster-start.spec.ts:[0-9]+:[0-9]+$|account-plan-retry.spec.ts:[0-9]+:[0-9]+$|usage.spec.ts:[0-9]+:[0-9]+$" run.log | sort | uniq -c
  if ((status)); then grep -E "^ +Error: |^ +[-+] +" run.log | sort | uniq -c | head -14; grep "✘" run.log | grep -v "$name" | cut -c1-200 | head -5; fi
}
one=(--grep "$name" $spec)
beside=(--grep "$name|ADE-938 review|ADE-944 slow reads" $spec ui/e2e/usage.spec.ts ui/e2e/account-plan-retry.spec.ts)
round "WITHOUT the lines, 1 worker" without.ts 20 1 "${one[@]}"
round "WITH the lines, 1 worker" with.ts 20 1 "${one[@]}"
round "WITHOUT the lines, 4 workers" without.ts 20 4 "${beside[@]}"
round "WITH the lines, 4 workers" with.ts 20 4 "${beside[@]}"
python3 - <<'P' || exit 1
p = "ui/src/overview/LimitsCard.tsx"; t = open(p).read()
a = "projectId: () => (props.open ? props.projectId : undefined),"
assert t.count(a) == 1
open(p, "w").write(t.replace(a, "projectId: () => undefined,"))
P
bun run build > build.log 2>&1 || { tail -20 build.log; exit 1; }
round "WITH the lines, the card reads nothing" with.ts 3 1 "${one[@]}"
git checkout -q HEAD -- ui/src
python3 - <<'P' || exit 1
p = "ui/src/core/CoreRoster.tsx"; t = open(p).read()
a = "  const startPlan = useRoleAccountPlan({\n"
assert t.count(a) == 1
open(p, "w").write(t.replace(a, """  createEffect(planProject, (id, before) => {
    if (id || !before) return;
    const timer = setInterval(
      () => void props.controls.accounts()?.getPlan(before),
      800,
    );
    return () => clearInterval(timer);
  });
""" + a))
P
bun run build > build.log 2>&1 || { tail -20 build.log; exit 1; }
round "WITH the lines, the closed list goes on reading" with.ts 5 1 "${one[@]}"
exit 0
