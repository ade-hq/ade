#!/usr/bin/env bash
set -uo pipefail
arm=${1:?expected joined or without-rule}
module=ipc::control::tests::account_plan::dispatch_wake
parent=crates/ade-core/src/ipc/control/tests/account_plan/dispatch_wake.rs
line=$(grep -nF 'assert_eq!(refused["error"]["admitted"], false, "{refused}");' "$parent" | cut -d: -f1)
if [[ ! "$line" =~ ^[0-9]+$ ]]; then
  echo "The first charged confirmation assertion must occur once"
  exit 1
fi

mkdir -p proof
failed=0

rounds() {
  local name=$1 short=${1##*::} expected=$2 round log status count=0
  for round in {1..10}; do
    log="proof/$short-$round.log"
    status=0
    cargo test --locked -p ade-core --no-fail-fast --features test-loopback,sandbox --lib \
      -- "$module::$name" --exact --show-output >"$log" 2>&1 || status=$?
    echo "##### $arm $short, round $round of 10"
    cat "$log"
    if ! grep -aq '^running 1 test' "$log"; then
      echo "NOT RUN: $module::$name"
    elif [[ "$expected" == pass && "$status" -eq 0 ]] &&
      grep -aqF "test $module::$name ... ok" "$log" &&
      grep -aq '^test result: ok. 1 passed; 0 failed;' "$log"; then
      count=$((count + 1))
    elif [[ "$expected" == first-assertion && "$status" -eq 101 ]] &&
      grep -aqF "test $module::$name ... FAILED" "$log" &&
      grep -aq '^test result: FAILED. 0 passed; 1 failed;' "$log" &&
      grep -aqE "panicked at .*dispatch_wake\.rs:$line:" "$log"; then
      count=$((count + 1))
    fi
  done
  echo "RESULT $module::$name: $count of 10 at $expected"
  if [[ "$count" -ne 10 ]]; then
    failed=1
  fi
}

expected=pass
if [[ "$arm" == without-rule ]]; then
  expected=first-assertion
fi
rounds late_press::a_late_answer_with_room_does_not_open_a_used_up_codex_account_to_a_resume "$expected"
rounds late_press::a_late_answer_without_numbers_does_not_open_a_used_up_codex_account_to_a_resume "$expected"
if [[ "$arm" == joined ]]; then
  rounds codex_keeps_its_unread_task_at_its_own_limit_on_resume pass
fi
exit "$failed"
