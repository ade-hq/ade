#!/usr/bin/env bash
# Probe for ADE-859, on its own branch only. One binary; W859_OFF takes checks out of it from the
# point where a case holds a look.
set -uo pipefail

cargo test --locked -p ade-core --features sandbox --lib --no-run \
  --message-format=json-render-diagnostics > build.json || exit 1
bin=$(node -e 'const fs = require("fs");
  for (const line of fs.readFileSync("build.json", "utf8").split("\n").filter(Boolean)) {
    const { executable, profile } = JSON.parse(line);
    if (executable && profile?.test) console.log(executable.replaceAll("\\", "/"));
  }')
[[ -f $bin ]] || { echo "no test binary: $bin"; exit 1; }
cd crates/ade-core

mapfile -t cases < <("$bin" standing::restart::ade859_ --list | tr -d '\r' | sed -n 's/: test$//p')
((${#cases[@]} == 3)) || { echo "expected 3 cases, found ${#cases[@]}"; exit 1; }
# The case on main's line of work that sends a reading into a held attempt.
old=a_reading_that_comes_during_an_attempt_wakes_its_wait
mapfile -t more < <("$bin" "standing::restart::$old" --list | tr -d '\r' | sed -n 's/: test$//p')
((${#more[@]} == 1)) || { echo "expected 1 old case, found ${#more[@]}"; exit 1; }
cases+=("${more[@]}")

# What each variant has to give: the cases that have to be red. All others have to be green.
declare -A red=(
  [none]=""
  [newer]="ade859_a_later_reset_comes_during_the_look ade859_an_earlier_reset_comes_during_the_look a_reading_that_comes_during_an_attempt_wakes_its_wait"
  [retain]=""
  [renew]=""
  [retain,renew]="ade859_the_live_worker_reports_a_new_limit_during_the_look"
)
table=()
unexpected=0
for off in none newer retain renew retain,renew; do
  for name in "${cases[@]}"; do
    short=${name##*::}
    W859_OFF=$off "$bin" "$name" --exact --nocapture > run.log 2>&1
    status=$?
    want=green
    [[ " ${red[$off]} " == *" $short "* ]] && want=red
    if grep -aq "^test result: ok. 1 passed; 0 failed;" run.log && ((status == 0)); then
      got=green
    elif grep -aq "^test result: FAILED. 0 passed; 1 failed;" run.log; then
      got=red
    else
      got="no-result(exit $status)"
    fi
    echo "=== $PART off=$off $short: $got (wanted $want)"
    grep -a "W859 " run.log | sed 's/^.*W859 /W859 /'
    if [[ $got != green ]]; then
      grep -a -A3 "panicked at" run.log
    fi
    table+=("$PART | off=$off | $short | $got | wanted $want")
    [[ $got == "$want" ]] || unexpected=1
  done
done
echo "=== $PART table"
printf '%s\n' "${table[@]}"
exit "$unexpected"
