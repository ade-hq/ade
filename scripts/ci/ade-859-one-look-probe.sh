#!/usr/bin/env bash
set -euo pipefail

fix=$(git rev-parse HEAD^)
original=$(git rev-parse "$fix^")
baseline=470c214b210aac037150cca95e486e03c4fc019f
asked=crates/ade-core/src/ipc/control/tests/account_plan/standing/stopped_work/orderly_stop/silent_sign_in/asked_once.rs
copies="$RUNNER_TEMP/ade-859-one-look"
mkdir -p "$copies"
cp scripts/ci/ade-859-one-look-probe.rs "$copies/common.rs"
case_name=a_core_that_stops_within_the_one_look_asks_no_third_time
test_module=ipc::control::tests::account_plan::standing::stopped_work::orderly_stop::silent_sign_in::asked_once
git show "$original:$asked" > "$copies/original.rs"
awk -v name="$case_name" '
  $0 == "async fn " name "() {" {
    print "#[tokio::test(flavor = \"multi_thread\", worker_threads = 2)]"
    print "async fn ade_859_trace_original_one_look() {"
    copying = 1
    next
  }
  copying {
    if ($0 == "    team.restarts().await;") {
      print "    let _trace = OneLookStopTrace::new(&team.core);"
    }
    print
    if ($0 == "}") exit
  }
' "$copies/original.rs" > "$copies/control.rs"
grep -Fq 'async fn ade_859_trace_original_one_look()' "$copies/control.rs"

build_and_measure() {
  local reference="$1" ref="$2"
  git switch --detach "$ref"
  git log -1 --format="ADE859_HEAD ref=$reference %H %s"
  bun install --frozen-lockfile
  bun run build
  printf '\ninclude!(env!("ADE_859_PROBE_FIXTURE"));\n' >> "$asked"
  export ADE_859_REFERENCE="$reference"
  export ADE_859_PROBE_FIXTURE="$copies/common.rs"
  if [[ "$reference" == candidate ]]; then
    cat "$copies/common.rs" "$copies/control.rs" > "$copies/candidate.rs"
    export ADE_859_PROBE_FIXTURE="$copies/candidate.rs"
  fi
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run
}

run_test() {
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib \
    "$test_module::$1" -- --exact --nocapture --test-threads=1
}

passed() {
  run_test "$1" 2>&1 | tee "$2" &&
    grep -Eq '^running 1 test[[:space:]]*$' "$2" &&
    grep -Fq 'test result: ok. 1 passed; 0 failed; 0 ignored' "$2"
}

failed=0
for reference in baseline candidate; do
  ref="$baseline"
  if [[ "$reference" == candidate ]]; then ref="$fix"; fi
  build_and_measure "$reference" "$ref"
  for round in 1 2 3; do
    log="$copies/$reference-$round.log"
    printf 'ADE859_ROUND ref=%s round=%s\n' "$reference" "$round"
    passed ade_859_measure_a_close_during_the_one_look "$log" &&
      grep -Fq "ADE859_MEASURE ref=$reference " "$log" &&
      grep -Fq "ADE859_REOPEN ref=$reference " "$log" || failed=1
  done
  if [[ "$reference" == candidate ]]; then
    for round in 1 2 3; do
      printf 'ADE859_FIXED_ROUND %s\n' "$round"
      passed "$case_name" "$copies/fixed-$round.log" || failed=1
    done
    log="$copies/control.log"
    if run_test ade_859_trace_original_one_look 2>&1 | tee "$log"; then
      printf 'Original fixture unexpectedly passed\n'
      failed=1
    fi
    grep -Fq 'test result: FAILED. 0 passed; 1 failed; 0 ignored' "$log" &&
      grep -Fq 'left: Forced' "$log" &&
      grep -Fq 'right: Graceful' "$log" &&
      grep -Eq 'ADE859_TRACE at_ms=[0-9]+ store.close_unconfirmed$' "$log" || failed=1
  fi
  git restore -- "$asked"
done
exit "$failed"
