#!/usr/bin/env bash
set -euo pipefail

base=f747346c023f06e91b0315a123297a56b37e3a47
scene=a_crash_after_a_successful_turn_does_not_inherit_the_old_limit_date
source=crates/ade-core/src/ipc/control/tests/account_plan/standing/goes_on.rs
case_name="ipc::control::tests::account_plan::standing::goes_on::$scene"
root=$PWD
logs=$root/artifacts/ade-996-crash
baseline=$RUNNER_TEMP/ade-996-main
template=$root/.github/probes/ade-996/goes-on.rs
mkdir -p "$logs"
git fetch --depth=1 origin "$base"
git worktree add --detach "$baseline" "$base"
test "$(git -C "$baseline" rev-parse HEAD)" = "$base"

setup_page() (
  cd "$1"
  node scripts/check-public.mjs
  bun install --frozen-lockfile
  bun run build
)

prepare_case() {
  node --input-type=module - "$template" "$1/$source" "$2" "$scene" <<'JS'
import { readFileSync, writeFileSync } from 'node:fs';
const [templatePath, file, arm, scene] = process.argv.slice(2);
const baseline = arm === 'main';
const source = readFileSync(file, 'utf8');
const template = readFileSync(templatePath, 'utf8')
  .replaceAll('REQUIRE_LIVE_MARK', String(!baseline))
  .replaceAll('REPORT_PROMPT_ID', String(arm !== 'without-id'))
  .replaceAll('ROLE_ID', baseline ? 'role_id.as_str().unwrap()' : 'role_id.as_str()');
const start = `#[tokio::test(flavor = "multi_thread", worker_threads = 2)]\nasync fn ${scene}()`;
const offset = source.indexOf(start);
if (baseline) {
  if (offset !== -1) throw new Error('Main must have no copy of the crash case');
  writeFileSync(file, source + template);
} else {
  if (offset === -1) throw new Error('The delivery crash case is missing');
  const next = source.indexOf('\n/// Event: a lead sends an agent on,', offset);
  if (next === -1) throw new Error('The end of the delivery crash case is missing');
  writeFileSync(file, source.slice(0, offset) + template.trimStart() + source.slice(next));
}
JS
}

compile_arm() (
  local tree=$1 arm=$2 target=$3
  cd "$tree"
  local log="$logs/compile-$arm.jsonl"
  if ! CARGO_TARGET_DIR="$target" cargo test --locked -p ade-core \
    --features test-loopback,sandbox --lib --no-run --message-format=json > "$log" 2>&1; then
    tail -n 50 "$log"
    exit 1
  fi
  node --input-type=module - "$log" "$RUNNER_TEMP/ade-996-$arm" <<'JS'
import { copyFileSync, readFileSync } from 'node:fs';
const [log, destination] = process.argv.slice(2);
const targets = readFileSync(log, 'utf8').split('\n').flatMap((line) => {
  if (!line.startsWith('{')) return [];
  const entry = JSON.parse(line);
  if (entry.reason !== 'compiler-artifact' || !entry.profile.test ||
      entry.target.name !== 'ade_core' || !entry.executable) return [];
  return [entry.executable];
});
if (targets.length !== 1) throw new Error(`Expected one core test binary, got ${targets.length}`);
copyFileSync(targets[0], destination);
JS
  chmod +x "$RUNNER_TEMP/ade-996-$arm"
  "$RUNNER_TEMP/ade-996-$arm" "$case_name" --exact --list | grep -Fx "$case_name: test"
)

setup_page "$root"
CARGO_TARGET_DIR="$RUNNER_TEMP/ade-996-target-product" cargo clippy --locked -p ade-core \
  --features test-loopback,sandbox --all-targets -- -D warnings
setup_page "$baseline"
prepare_case "$baseline" main
prepare_case "$root" with-id
compile_arm "$root" with-id "$RUNNER_TEMP/ade-996-target-product"
git restore --source=HEAD -- "$source"
prepare_case "$root" without-id
compile_arm "$root" without-id "$RUNNER_TEMP/ade-996-target-product"
git restore --source=HEAD -- "$source"
compile_arm "$baseline" main "$RUNNER_TEMP/ade-996-target-main"

failed=0
for arm in with-id without-id main; do
  tree=$root
  if [[ $arm == main ]]; then tree=$baseline; fi
  for round in {1..10}; do
    log="$logs/$arm-$round.log"
    printf '\n%s round %d of 10\n' "$arm" "$round"
    status=0
    (cd "$tree/crates/ade-core" && "$RUNNER_TEMP/ade-996-$arm" "$case_name" --exact --show-output) > "$log" 2>&1 || status=$?
    cat "$log"
    grep -aFx 'running 1 test' "$log" || failed=1
    grep -aF 'post-exit duty passes =' "$log" || failed=1
    grep -aF 'before exit: live mark reset =' "$log" || failed=1
    if [[ $arm == without-id ]]; then
      test "$status" = 101 || failed=1
      grep -aF "test $case_name ... FAILED" "$log" || failed=1
      grep -aF 'the selected Claude generation started' "$log" || failed=1
      grep -aF 'NEVER,' "$log" || failed=1
    else
      test "$status" = 0 || failed=1
      grep -aF "test $case_name ... ok" "$log" || failed=1
      grep -aE '^test result: ok\. 1 passed; 0 failed;' "$log" || failed=1
    fi
  done
done
test "$failed" = 0
