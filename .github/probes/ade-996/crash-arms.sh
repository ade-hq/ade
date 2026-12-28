#!/usr/bin/env bash
set -euo pipefail

mode=${1:?compile or rounds}
arm=${2:?with-id, without-id or main}
base=2aef9a1587c24d31de58a4b49a9491f1a93c4697
scene=a_crash_after_a_successful_turn_does_not_inherit_the_old_limit_date
source=crates/ade-core/src/ipc/control/tests/account_plan/standing/goes_on.rs
case_name="ipc::control::tests::account_plan::standing::goes_on::$scene"
root=$PWD
tree=$root
logs=$root/artifacts/ade-996-crash
mkdir -p "$logs"

case "$arm" in
  with-id|without-id) ;;
  main)
    tree=$RUNNER_TEMP/ade-996-main
    git fetch --depth=1 origin "$base"
    git worktree add --detach "$tree" "$base"
    test "$(git -C "$tree" rev-parse HEAD)" = "$base"
    ;;
  *) printf 'Unknown arm %s\n' "$arm" >&2; exit 2 ;;
esac

node --input-type=module - "$root/.github/probes/ade-996/goes-on.rs" "$tree/$source" "$arm" "$scene" <<'JS'
import { readFileSync, writeFileSync } from 'node:fs';
const [templatePath, file, arm, scene] = process.argv.slice(2);
const main = arm === 'main';
const source = readFileSync(file, 'utf8');
const template = readFileSync(templatePath, 'utf8')
  .replaceAll('REQUIRE_LIVE_MARK', String(!main))
  .replaceAll('REPORT_PROMPT_ID', String(arm !== 'without-id'));
const start = `#[tokio::test(flavor = "multi_thread", worker_threads = 2)]\nasync fn ${scene}()`;
const offset = source.indexOf(start);
if (main) {
  if (offset !== -1) throw new Error('Main must have no copy of the crash case');
  writeFileSync(file, source + template);
} else {
  if (offset === -1) throw new Error('The delivery crash case is missing');
  const next = source.indexOf('\n/// Event: a lead sends an agent on,', offset);
  if (next === -1) throw new Error('The end of the delivery crash case is missing');
  writeFileSync(file, source.slice(0, offset) + template.trimStart() + source.slice(next));
}
JS
cd "$tree"
printf 'Arm %s, source %s\n' "$arm" "$(git rev-parse HEAD)"
node scripts/check-public.mjs
bun install --frozen-lockfile
bun run build
if [[ $mode == compile ]]; then
  cargo clippy --locked -p ade-core --features test-loopback,sandbox --tests -- -D warnings 2>&1 | tee "$logs/$arm-clippy.log"
  exit 0
fi
test "$mode" = rounds

# The matching compile job has passed. Build the test executable on this fresh runner.
cargo test --locked -p ade-core --features test-loopback,sandbox --lib --no-run 2>&1 | tee "$logs/$arm-build.log"
passed=0
for round in {1..10}; do
  log="$logs/$arm-$round.log"
  printf '\n%s round %d of 10\n' "$arm" "$round"
  status=0
  cargo test --locked -p ade-core --features test-loopback,sandbox --lib "$case_name" \
    -- --exact --show-output > "$log" 2>&1 || status=$?
  cat "$log"
  if grep -aFx 'running 1 test' "$log" \
    && grep -aF 'post-exit duty passes =' "$log" \
    && grep -aF 'before exit: live mark reset =' "$log"; then
    if [[ $arm == without-id ]]; then
      if test "$status" = 101 \
        && grep -aF "test $case_name ... FAILED" "$log" \
        && grep -aF 'the selected Claude generation started' "$log" \
        && grep -aF 'NEVER,' "$log"; then
        passed=$((passed + 1))
      fi
    elif test "$status" = 0 \
      && grep -aF "test $case_name ... ok" "$log" \
      && grep -aE '^test result: ok\. 1 passed; 0 failed;' "$log"; then
      passed=$((passed + 1))
    fi
  fi
done
printf '\n%s: %d of 10 rounds matched the expected outcome\n' "$arm" "$passed"
test "$passed" = 10
