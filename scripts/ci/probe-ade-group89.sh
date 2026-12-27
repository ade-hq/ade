#!/usr/bin/env bash
set -euo pipefail

group=${1:?Choose verify or a case group}
if [[ "$group" == verify ]]; then
  git merge-base --is-ancestor "$DELIVERY" HEAD
  git diff --exit-code "$DELIVERY" HEAD -- crates ui docs contracts Cargo.toml Cargo.lock package.json bun.lock rust-toolchain.toml
  exit
fi

prefix=ipc::control::tests::account_plan
passed=0
failed=0
missing=0
log_dir=artifacts/group89
mkdir -p "$log_dir"

run_cases() {
  local module=$1 case_name full_name status log
  shift
  for case_name in "$@"; do
    full_name="$prefix::$module::$case_name"
    log="$log_dir/${module//::/-}--$case_name.log"
    status=0
    cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$full_name" -- --exact --nocapture >"$log" 2>&1 || status=$?

    cat "$log"
    if ! grep -Fxq 'running 1 test' "$log"; then
      printf 'NOT RUN %s (exit %s)\n' "$full_name" "$status"
      missing=$((missing + 1))
    elif [[ "$status" == 0 ]] && grep -Fq 'test result: ok. 1 passed; 0 failed;' "$log"; then
      printf 'PASS %s\n' "$full_name"
      passed=$((passed + 1))
    else
      printf 'FAIL %s (exit %s)\n' "$full_name" "$status"
      failed=$((failed + 1))
    fi
  done
}

queued=a_persons_queued_dispatch_does_not_resume_after_codex_credits_turn_on

case "$group" in
  queued-case)
    run_cases dispatch_wake "$queued"
    printf 'Queued credit case: %d passed, %d failed, %d did not run\n' "$passed" "$failed" "$missing"
    test "$passed" = 1 && test "$failed" = 0 && test "$missing" = 0
    ;;
  restart-hook-users)
    status=0
    for module in kept_client standing::limit_move standing::missing_package standing::restart \
      standing::stopped_work::orderly_stop window_close dispatch_wake; do
      log="$log_dir/restart-hook-${module//::/-}.log"
      printf '\nRestart hook group %s\n' "$module"
      result=0
      cargo test --locked -p ade-core --features test-loopback,sandbox --lib \
        "$prefix::$module::" -- --nocapture >"$log" 2>&1 || result=$?
      cat "$log"
      if [[ "$result" != 0 ]] || ! grep -Eq '^running [1-9][0-9]* tests?$' "$log"; then
        status=1
      fi
    done
    exit "$status"
    ;;
  queued-control)
    git diff --exit-code
    python - <<'PYTHON'
from pathlib import Path

source = Path("crates/ade-core/src/pty/lifecycle/roles.rs")
text = source.read_text(encoding="utf-8")
start = "                // The caller queued the dispatch before these billing terms were known.\n"
end = "                if gated\n                    && by_person\n                    && (gates.asked() || gates == Gates::StrictHandover)\n"
assert text.count(start) == text.count(end) == 1
index = text.index(start)
source.write_text(text[:index] + text[text.index(end, index):], encoding="utf-8", newline="\n")
PYTHON
    git diff --check
    log="$log_dir/queued-control.log"
    status=0
    cargo test --locked -p ade-core --features test-loopback,sandbox --lib \
      "$prefix::dispatch_wake::$queued" -- --exact --nocapture >"$log" 2>&1 || status=$?
    cat "$log"
    test "$status" = 101
    grep -Fx 'running 1 test' "$log"
    grep -F 'left: String("admitted")' "$log"
    grep -F 'right: "refused"' "$log"
    ;;
  *)
    printf 'Unknown case group: %s\n' "$group" >&2
    exit 2
    ;;
esac
