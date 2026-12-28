#!/usr/bin/env bash
# Runs each case 20 times in a row, one process per run, and stops at the first failure.
set -euo pipefail

os=$1
features=$2
group=$3
plan=ipc::control::tests::account_plan
charges=(
  "$plan::extra_usage::review::a_stop_while_extra_charges_are_checked_wins_over_the_start"
  "$plan::extra_usage::review::a_press_that_chooses_again_waits_five_seconds_for_charges_in_all"
  "$plan::extra_usage::review::a_chosen_account_is_asked_within_the_same_five_seconds"
)
dated=(
  "$plan::standing::goes_on::a_passed_reset_needs_a_new_limits_answer_when_room_predates_the_stop"
  "$plan::standing::goes_on::room_read_after_a_dated_reset_does_not_need_another_limits_answer"
)

case "$os/$features/$group" in
  Linux/sandbox/all) cases=("${charges[@]}" "${dated[@]}") ;;
  macOS/sandbox/charges) cases=("${charges[@]}") ;;
  macOS/test-loopback,sandbox/dated) cases=("${dated[@]}") ;;
  *) exit 2 ;;
esac

mkdir -p out
record=out/results.tsv
if [[ ! -s $record ]]; then
  printf 'os\tcase\titeration\toutcome\tseconds\n' | tee "$record"
fi

for case in "${cases[@]}"; do
  short=${case##*::}
  for round in $(seq 1 20); do
    log=out/$short.$round.log
    began=$SECONDS
    outcome=ok
    cargo test --locked -p ade-core --features "$features" --lib -- \
      "$case" --exact --nocapture >"$log" 2>&1 || outcome=FAILED
    # A name that matches nothing, or a case that leaves early, is no pass.
    grep -Fq 'test result: ok. 1 passed; 0 failed;' "$log" || outcome=FAILED
    ! grep -Fq 'is unavailable on this platform' "$log" || outcome=NOT_RUN
    printf '%s\t%s\t%s\t%s\t%s\n' "$os" "$short" "$round" "$outcome" "$((SECONDS - began))" |
      tee -a "$record"
    grep -E "^(test result:|dated recovery caller:|Stays second after recovery:)" "$log" || true
    if [[ $outcome != ok ]]; then
      echo "::error::$os: $short, iteration $round: $outcome"
      cat "$log"
      exit 1
    fi
  done
done
