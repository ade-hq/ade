#!/usr/bin/env bash
set -euo pipefail

carrier=$1
operation=$2
shift 2
probe="$carrier/scripts/ci/ade-1258-probe.mjs"
source_dir=crates/ade-core/src
silent=ipc::control::tests::account_plan::standing::stopped_work::orderly_stop::silent_sign_in
case_name="$silent::asked_once::a_reading_too_old_by_the_one_look_ends_the_wait_without_a_question"
giver_case="$silent::an_answer_within_the_hour_starts_the_stopped_agent_once"
unit_case=notifications::tests::language::a_silent_client_is_named_with_the_next_question_and_after_the_last_one

prepare() {
  local arm=$1
  test "$(git rev-parse HEAD)" = "$arm"
  test "$(git -C "$carrier" show -s --format=%P HEAD)" = "$REPAIRED"
  diff -u <(printf '%s\n' \
      .github/workflows/ade-1258-midnight.yml \
      scripts/ci/ade-1258-prepare.sh \
      scripts/ci/ade-1258-probe.mjs) \
    <(git -C "$carrier" diff --no-renames --name-only "$REPAIRED" HEAD)
  test -d contracts
  printf 'ADE1258 arm=%s carrier=%s features=%s\n' "$arm" "$(git -C "$carrier" rev-parse HEAD)" "$FEATURES"

  node "$probe" overlay
  local silent_path="$source_dir/ipc/control/tests/account_plan/standing/stopped_work/orderly_stop/silent_sign_in"
  local -a overlay=(
    "$silent_path.rs"
    "$silent_path/asked_once.rs"
    "$source_dir/notifications/stopped.rs"
    "$source_dir/pty/lifecycle/managed_plan/silence.rs"
  )
  rustfmt --edition 2024 --config skip_children=true "${overlay[@]}"
  git diff --check
  diff -u <(printf '%s\n' "${overlay[@]}" | LC_ALL=C sort) <(git diff --name-only | LC_ALL=C sort)
  mkdir -p ui/dist
  printf '<!doctype html>\n' > ui/dist/index.html
}

run_case() {
  local kind=$1 name=$2 logfile=$3
  shift 3
  local status=0
  (cd crates/ade-core && env "$@" "$binary" "$name" --exact --nocapture) 2>&1 |
    tee "$logfile" || status=${PIPESTATUS[0]}
  printf 'ADE1258 case=%s mode=%s status=%s\n' "$name" "$kind" "$status" | tee -a "$logfile"
  node "$probe" verify "$kind" "$logfile" "$status"
}

run_arm() {
  local kind=$1
  local logs="$RUNNER_TEMP/ade-1258/$kind"
  export CARGO_TARGET_DIR="$RUNNER_TEMP/ade-1258-target"
  mkdir -p "$logs"
  cargo test --locked -p ade-core --features "$FEATURES" --lib --no-run \
    --message-format=json-render-diagnostics > "$logs/build.jsonl" 2> >(tee "$logs/build.stderr" >&2)
  binary=$(jq -ers '
    [.[] | select(.reason == "compiler-artifact"
      and .target.name == "ade_core" and .target.kind == ["lib"]
      and .profile.test and .executable != null) | .executable] | unique
    | if length == 1 then .[0] else error("expected one ade_core library test executable") end
  ' "$logs/build.jsonl")
  test -x "$binary"

  local lib
  lib=$(dpkg-query -L libfaketime | grep -E '/libfaketime\.so\.1$')
  test -f "$lib"
  local -a fake=(TZ=UTC LC_ALL=C "LD_PRELOAD=$lib" FAKETIME_DONT_FAKE_MONOTONIC=1 ADE_1258_PROOF=1)
  local -a night=("${fake[@]}" 'FAKETIME=@2027-01-01 23:59:05' ADE_1258_OVERNIGHT=1)
  local -a day=("${fake[@]}" 'FAKETIME=@2027-01-01 12:00:00')

  run_case "$kind" "$case_name" "$logs/midnight.log" "${night[@]}"
  if [[ $kind == red ]]; then
    return
  fi

  run_case unit "$unit_case" "$logs/fixed-clock-unit.log" TZ=UTC
  run_case same-day "$case_name" "$logs/same-day.log" "${day[@]}"
  run_case giver-night "$giver_case" "$logs/giver-night.log" "${night[@]}"
  run_case giver-day "$giver_case" "$logs/giver-day.log" "${day[@]}"

  local caller
  for caller in \
    a_client_with_the_bare_status_alone_is_asked_once_more_and_no_further \
    a_key_behind_a_silent_client_starts_nobody_after_a_stop \
    a_client_that_answers_at_the_one_look_takes_the_agent \
    a_core_that_stops_within_the_one_look_asks_once_more_at_the_named_time \
    a_persons_start_before_the_one_look_goes_at_once \
    cut_off::a_client_that_is_silent_at_the_repeat_ends_the_wait \
    cut_off::a_repeat_that_is_cut_off_too_ends_the_wait_at_once \
    cut_off::a_question_without_a_result_is_not_repeated_while_the_core_runs \
    cut_off::a_try_for_another_account_leaves_the_repeat_its_time
  do
    run_case shared "$silent::asked_once::$caller" "$logs/${caller##*::}.log" "${day[@]}"
  done
}

case "$operation" in
  prepare) prepare "$@" ;;
  run) run_arm "$@" ;;
  *) exit 2 ;;
esac
