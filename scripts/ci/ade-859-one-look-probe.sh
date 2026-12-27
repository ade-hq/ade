#!/usr/bin/env bash
set -euo pipefail

fix=0f54fda523d2f081c444b07a82d420e2d6f9f18b
git merge-base --is-ancestor "$fix" HEAD
original=$(git rev-parse "$fix^")
baseline=470c214b210aac037150cca95e486e03c4fc019f
without=40865152516a7565a078462b78ec78306e361ecb
core_tests=crates/ade-core/src/ipc/control/tests.rs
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

# Group 78 predates the stand-in's open branch. Copy only that branch.
git show "$fix:$core_tests" > "$copies/group80-core-tests.rs"
awk '
  /^                    if method == "open" \{$/ { copying = 1 }
  copying { print; if ($0 == "                    }") exit }
' "$copies/group80-core-tests.rs" > "$copies/open-branch.rs"
grep -Fq 'ctx.sleep' "$copies/open-branch.rs"

observe_silent_client() {
  if [[ "$1" == baseline ]]; then
    awk -v fixture="$copies/open-branch.rs" '
      /let status = if method == "untold"/ {
        while ((getline line < fixture) > 0) print line
        close(fixture)
      }
      { print }
    ' "$core_tests" > "$copies/core-tests.rs"
    cp "$copies/core-tests.rs" "$core_tests"
  fi
  # Give the case the fake process PID without changing its exit behaviour.
  awk '
    { print }
    /^                        let named = home.as_ref\(\).unwrap\(\).join\("auth-method"\);$/ {
      print "                        fs::write(named.with_file_name(\"ade859-open-pid\"), ctx.pid().to_string()).unwrap();"
    }
  ' "$core_tests" > "$copies/core-tests.rs"
  test "$(grep -c ade859-open-pid "$copies/core-tests.rs")" = 1
  cp "$copies/core-tests.rs" "$core_tests"
}

prepare_fixture() {
  local reference="$1" ref="$2"
  git switch --detach "$ref"
  git log -1 --format="ADE859_HEAD ref=$reference %H %s"
  bun install --frozen-lockfile
  bun run build
  observe_silent_client "$reference"
  printf '\ninclude!(env!("ADE_859_PROBE_FIXTURE"));\n' >> "$asked"
  export ADE_859_REFERENCE="$reference"
  export ADE_859_PROBE_FIXTURE="$copies/common.rs"
  if [[ "$reference" == candidate ]]; then
    cat "$copies/common.rs" "$copies/control.rs" > "$copies/candidate.rs"
    export ADE_859_PROBE_FIXTURE="$copies/candidate.rs"
  fi
}

reference_commit() {
  case "$1" in
    baseline) printf '%s\n' "$baseline" ;;
    without859) printf '%s\n' "$without" ;;
    candidate) printf '%s\n' "$fix" ;;
    *) printf 'Unknown comparison head: %s\n' "$1" >&2; return 1 ;;
  esac
}

if [[ "${1:-}" == check ]]; then
  reference="$2"
  ref=$(reference_commit "$reference")
  prepare_fixture "$reference" "$ref"
  cargo check --locked -p ade-core --features test-loopback,sandbox --tests
  exit
fi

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
for reference in baseline without859 candidate; do
  ref=$(reference_commit "$reference")
  prepare_fixture "$reference" "$ref"
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run
  for round in 1 2 3 4; do
    export ADE_859_SILENCE_SECS=4
    if [[ "$round" == 4 ]]; then export ADE_859_SILENCE_SECS=8; fi
    log="$copies/$reference-$round.log"
    printf 'ADE859_ROUND ref=%s round=%s seconds=%s\n' "$reference" "$round" "$ADE_859_SILENCE_SECS"
    passed ade_859_measure_a_close_during_the_one_look "$log" &&
      grep -Fq "ADE859_SILENCE ref=$reference seconds=$ADE_859_SILENCE_SECS " "$log" &&
      grep -Fq "ADE859_MEASURE ref=$reference seconds=$ADE_859_SILENCE_SECS " "$log" &&
      grep -Fq "ADE859_STORE ref=$reference seconds=$ADE_859_SILENCE_SECS " "$log" &&
      grep -Fq "ADE859_REOPEN ref=$reference seconds=$ADE_859_SILENCE_SECS " "$log" || failed=1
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
  git restore -- "$asked" "$core_tests"
done
if ! awk '
  /ADE859_REVALIDATED/ {
    reading = $5 " " $7
    print reading
    if (count++ == 0) first = reading
    if (reading != first) differs = 1
  }
  END { if (differs || count != 12) exit 1 }
' "$copies"/baseline-[1-4].log "$copies"/without859-[1-4].log "$copies"/candidate-[1-4].log; then
  printf 'ADE859_INVALID: reopened state or updated_at differs, or a round did not reopen\n'
  failed=1
fi
exit "$failed"
