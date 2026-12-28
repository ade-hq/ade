#!/usr/bin/env bash
set -euo pipefail

mode=${1:?compile or rounds}
arm=${2:?arm name}
root=$PWD
tree=$root
logs=$root/artifacts/ade-996-stop-ids
mkdir -p "$logs"
if [[ $arm == main-with-id ]]; then
  base=8e2a835c2a4bc7f2ccfca09fe42a48b3c62e2de5
  tree=$RUNNER_TEMP/ade-996-main
  git fetch --depth=1 origin "$base"
  git worktree add --detach "$tree" "$base"
  test "$(git -C "$tree" rev-parse HEAD)" = "$base"
fi
node "$root/.github/probes/ade-996-stop-ids/prepare.mjs" "$tree" "$arm"
cd "$tree"
printf 'Arm %s source %s\n' "$arm" "$(git rev-parse HEAD)"
node scripts/check-public.mjs
bun install --frozen-lockfile
bun run build
if [[ $mode == compile ]]; then
  cargo clippy --locked -p ade-core --features test-loopback,sandbox --tests -- -D warnings
  exit 0
fi
test "$mode" = rounds
cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run \
  > "$logs/$arm-build.log" 2>&1 || { cat "$logs/$arm-build.log"; exit 1; }

namespace=ipc::control::tests::account_plan::standing
if [[ $arm == windows-crash ]]; then
  names=(goes_on::a_crash_after_a_successful_turn_does_not_inherit_the_old_limit_date)
else
  names=(restart::room_is_gone_on_for_once_until_a_turn_ends_well a_dialogue_gets_one_line_for_room_until_a_turn_ends_well)
fi
unexpected=0
for name in "${names[@]}"; do
  passed=0
  failed_at_assertion=0
  for round in {1..10}; do
    log="$logs/$arm-${name##*::}-$round.log"
    printf '\n%s %s round %d of 10\n' "$arm" "$name" "$round"
    status=0
    cargo test --locked -p ade-core --features test-loopback,sandbox --lib \
      "$namespace::$name" -- --exact --nocapture > "$log" 2>&1 || status=$?
    cat "$log"
    if [[ $arm == delivery-without-id ]]; then
      assertion='the selected Claude generation started: Timeout'
      if [[ $name != restart::* ]]; then
        assertion='account_plan.rs:508'
      fi
      if (( status == 101 )) && grep -q '^test result: FAILED\. 0 passed; 1 failed;' "$log" \
        && grep -qF "$assertion" "$log" && grep -q 'ADE996_AFTER_STOP' "$log"; then
        ((failed_at_assertion += 1))
      else
        unexpected=1
      fi
    elif (( status == 0 )) && grep -q '^test result: ok\. 1 passed; 0 failed;' "$log" \
      && { [[ $arm == windows-crash ]] || grep -q 'ADE996_AFTER_STOP' "$log"; }; then
      ((passed += 1))
    else
      unexpected=1
    fi
  done
  printf '%s %s: %d passed, %d expected reds\n' "$arm" "$name" "$passed" "$failed_at_assertion"
done
exit "$unexpected"
