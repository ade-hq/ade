#!/usr/bin/env bash
set -euo pipefail

case_path=crates/ade-core/src/ipc/control/tests/account_plan/codex_task_hook_wait.rs
scope_path=crates/ade-core/src/pty/lifecycle/roles/codex_task_start.rs
features=test-loopback,sandbox
mkdir -p proof
prefix=ipc::control::tests::account_plan::codex_task_hook_wait

summarize() {
  local log=$1
  grep -E '^running |^test .* \.\.\. |^test result:' "$log" || true
  grep -E -A 10 'panicked at|NO START|LATE/NEVER|^error(:|\[)' "$log" || true
}

run_log() {
  local label=$1
  local status=0
  shift
  "$@" > "proof/$label.log" 2>&1 || status=$?
  summarize "proof/$label.log"
  return "$status"
}

proof_times() {
  local log=$1
  grep -F 'Codex hook proof' "$log" > "${log%.log}-timings.txt" || return 1
  cat "${log%.log}-timings.txt"
}

case "${1:?Name a proof arm}" in
  starts)
    failed=0
    ADE_LOG=info run_log held-starts cargo test --locked -p ade-core --features "$features" \
      --lib "$prefix::" -- --nocapture || failed=1
    grep -Fq 'test result: ok. 18 passed; 0 failed' proof/held-starts.log || failed=1
    proof_times proof/held-starts.log || failed=1
    run_log release-cadence cargo test --locked -p ade-core --features "$features" --lib \
      pty::lifecycle::roles::codex_task_start::retry_tests::held_starts_keep_waiting_and_unknown_limits_get_only_three_tries \
      -- --exact --nocapture || failed=1
    grep -Fq 'test result: ok. 1 passed; 0 failed' proof/release-cadence.log || failed=1
    exit "$failed"
    ;;
  timings)
    ADE_LOG=info run_log proof-time cargo test --locked -p ade-core --features "$features" \
      --lib "$prefix::current_codex_hook_approval_admits_the_task_directly" -- --exact --nocapture
    grep -Fq 'test result: ok. 1 passed; 0 failed' proof/proof-time.log
    proof_times proof/proof-time.log
    ;;
  migrations)
    run_log migrations cargo test --locked -p ade-core --features "$features" --lib store::database::tests:: -- --nocapture
    grep -Eq 'test result: ok\. [1-9][0-9]* passed; 0 failed' proof/migrations.log
    ;;
  programs)
    failed=0
    run_log conformance cargo test --locked -p ade-core --features "$features" --test conformance -- --nocapture || failed=1
    grep -Eq 'test result: ok\. [1-9][0-9]* passed; 0 failed' proof/conformance.log || failed=1
    cargo metadata --locked --no-deps --format-version 1 > proof/metadata.json
    node --input-type=module - <<'JS' > proof/targets.txt
import { readFileSync } from "node:fs";
const { packages } = JSON.parse(readFileSync("proof/metadata.json", "utf8"));
const core = packages.find(({ name }) => name === "ade-core");
const programs = core.targets.filter(({ kind, name, src_path }) =>
  kind.includes("test") && name !== "conformance" && /[\\/]ade-core[\\/]tests[\\/]/.test(src_path),
);
if (!programs.length) throw new Error("No ade-core integration programs");
for (const { name } of programs) console.log("--test=" + name);
JS
    cat proof/targets.txt
    mapfile -t targets < proof/targets.txt
    run_log programs cargo test --locked -p ade-core --features "$features" \
      --no-fail-fast "${targets[@]}" || failed=1
    exit "$failed"
    ;;
  controls)
    # Run against the earlier product with only the two compatible cases copied across.
    output="$PWD/proof"
    work="$RUNNER_TEMP/ade-1123-control"
    failures=0
    git worktree add --detach "$work" ca1db44f438ba50cef554d40b7fd8709909124cf
    git -C "$work" apply "$PWD/.github/ade-1123-probe/ca1db44f4-cases.patch"
    checkpoint=$(git -C "$work" diff --name-only)
    test "$checkpoint" = "$(printf '%s\n' "$case_path" "$scope_path")"
    trap 'git -C "$work" restore -- "$case_path" "$scope_path"; git worktree remove "$work"' EXIT
    mkdir -p "$work/ui/dist"
    cp ui/dist/index.html "$work/ui/dist/index.html"
    export CARGO_TARGET_DIR="$PWD/target"
    for key in silent payment; do
      if test "$key" = silent; then
        test_name="$prefix::saved_hook_approval_that_gets_one_silent_proof_still_starts"
        assertion='a silent proof must be retried for the same saved approval'
      else
        test_name="$prefix::a_held_start_keeps_the_payment_terms_of_its_order"
        assertion='a held start must refuse changed payment terms'
      fi
      log="$output/control-$key.log"
      status=0
      (cd "$work" && cargo test --locked -p ade-core --features "$features" \
        --lib "$test_name" -- --exact --nocapture) > "$log" 2>&1 || status=$?
      summarize "$log"
      if test "$status" -ne 101 || ! grep -Fq "thread '$test_name'" "$log" ||
          ! grep -Fq "test $test_name ... FAILED" "$log" ||
          ! grep -Fq "$assertion" "$log"; then
        printf '::error::%s did not fail at its named assertion\n' "$test_name"
        failures=1
      fi
    done
    exit "$failures"
    ;;
  *) exit 2 ;;
esac
