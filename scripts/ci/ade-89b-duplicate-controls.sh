#!/usr/bin/env bash
set -euo pipefail

arm=$1
phase=$2
args=(--locked -p ade-core --features test-loopback,sandbox)

if [[ "$phase" == prepare ]]; then
  git diff --exit-code "$PRODUCT" -- crates contracts ui
  file=crates/ade-core/src/pty/lifecycle/roles.rs
  node --input-type=module - "$file" "$arm" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const [file, arm] = process.argv.slice(2);
const turn = {
  "without-start-turn": "self.role_turn(&args.project_id, &args.role.key)",
  "without-relaunch-turn": "self.role_turn(&project, &key)",
}[arm];
const pair = `        let own_turn = ${turn};\n        let _own_turn = own_turn.lock().expect("role turn poisoned");\n`;
let s = readFileSync(file, "utf8");
if (!turn || s.split(pair).length !== 2) throw Error("expected one matching role turn");
if (arm === "without-relaunch-turn") {
  const binding = "let (project, key, prepare, antigravity_account) = {";
  if (s.split(binding).length !== 2) throw Error("expected one relaunch tuple");
  s = s.replace(binding, binding.replace("key", "_key"));
}
writeFileSync(file, s.replace(pair, ""));
JS
  if [[ "$RUNNER_OS" == Linux ]]; then
    bash scripts/ci/hosted-setup.sh build keyring user-bus sandbox
  fi
  mkdir -p ui/dist
  printf '<!doctype html>\n' > ui/dist/index.html
  exit
fi

if [[ "$phase" == compile ]]; then
  cargo clippy "${args[@]}" --tests -- -D warnings
  exit
fi
[[ "$phase" == cases ]]

case=ipc::control::tests::account_plan::paid_sign_in::unpressed::a_start_that_is_asked_for_again_while_the_client_is_silent_starts_one_agent
status=0
cargo test "${args[@]}" --lib -- "$case" --exact --nocapture 2>&1 | tee case.log || status=$?
grep -Fx 'running 1 test' case.log
for road in NamedForANewAgent Resumed; do
  for same in true false; do
    if ! grep -qF "$road, the same operation $same:" case.log; then
      printf 'No final answer printed for %s, the same operation %s\n' "$road" "$same"
    fi
  done
done
if [[ "$status" == 0 ]]; then
  grep -E '^test result: ok\. 1 passed; 0 failed;' case.log
  [[ $(grep -Ec '^(NamedForANewAgent|Resumed), the same operation (true|false): asked [0-9]+,' case.log) == 4 ]]
else
  [[ "$status" == 101 ]]
  grep -F "$case' " case.log | grep -F 'panicked at'
  grep -E '^test result: FAILED\. 0 passed; 1 failed;' case.log
fi
