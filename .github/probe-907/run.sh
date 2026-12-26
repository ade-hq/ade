#!/usr/bin/env bash
# Probe of ADE-907, never merged: is the line of a slow opening seen in the log of green cases, is it
# absent when openings are quick, and is it absent from a core built as the RPM builds it?
set -uo pipefail
mkdir -p out
file=crates/ade-core/src/store/database.rs
text='slow opening of the store'
# One case opens the store on its own thread, the other lets a core open it on a thread of the core.
cases=(a_held_store_refuses_a_write_after_its_wait
  a_press_is_answered_in_time_while_another_program_holds_the_store)
bad=0
round() {
  local side=$1 name status lines
  for name in "${cases[@]}"; do
    cargo test --locked -p ade-core --features sandbox --lib -- "$name" >"out/$side-$name.log" 2>&1
    status=$?
    lines=$(grep -c "$text" "out/$side-$name.log")
    ran=$(grep -c "$name \.\.\. " "out/$side-$name.log")
    echo "PROBE $side $name status $status ran $ran lines $lines"
    [[ $status == 0 && $ran -ge 1 ]] || bad=1
    if [[ $side == zero ]]; then ((lines > 0)) || bad=1; else ((lines == 0)) || bad=1; fi
  done
}
round two-seconds
if [[ $RUNNER_OS == Linux ]]; then
  cargo build --locked -p ade-core --features sandbox --bin ade-core >out/debug.log 2>&1 || bad=1
  cargo build --locked --release -p ade-core --features sandbox --bin ade-core >out/release.log 2>&1 || bad=1
  debug=$(grep -ac "$text" target/debug/ade-core)
  release=$(grep -ac "$text" target/release/ade-core)
  echo "PROBE binaries with the text: debug $debug release $release"
  [[ $debug -ge 1 && $release == 0 && -s target/release/ade-core ]] || bad=1
fi
sed -i 's/^const SLOW_OPENING: Duration = Duration::from_secs(2);/const SLOW_OPENING: Duration = Duration::ZERO;/' "$file"
grep -q 'SLOW_OPENING: Duration = Duration::ZERO' "$file" || { echo "the limit was not changed"; exit 1; }
round zero
grep -h "$text" out/zero-*.log | head -6
exit $bad
