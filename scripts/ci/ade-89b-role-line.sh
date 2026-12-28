#!/usr/bin/env bash
set -euo pipefail

arm=$1
phase=$2
args=(--locked -p ade-core --features test-loopback,sandbox)

if [[ "$phase" == prepare ]]; then
  git diff --exit-code "$PRODUCT" -- crates contracts ui
  if [[ "$arm" == without-role-turn ]]; then
    file=crates/ade-core/src/pty/lifecycle/roles.rs
    node --input-type=module - "$file" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const file = process.argv[2];
const s = readFileSync(file, "utf8");
const guard = '        let _own_turn = own_turn.lock().expect("role turn poisoned");\n';
const pair = "        let own_turn = self.role_turn(&args.project_id, &args.role.key);\n" + guard;
if (s.split(pair).length !== 2) throw Error("expected one start-role guard");
writeFileSync(file, s.replace(pair, ""));
JS
  fi
  if [[ "$RUNNER_OS" == Linux ]]; then
    bash scripts/ci/hosted-setup.sh build keyring user-bus sandbox
  fi
  mkdir -p ui/dist
  printf '<!doctype html>\n' > ui/dist/index.html
  exit
fi

if [[ "$phase" == compile ]]; then
  if [[ "$arm" == candidate ]]; then
    cargo clippy --locked -p ade-core --tests -- -D warnings
  fi
  cargo clippy "${args[@]}" --tests -- -D warnings
  exit
fi
[[ "$phase" == cases ]]

if [[ "$arm" == without-role-turn ]]; then
  case=ipc::control::tests::account_plan::failed_answers::launch_roads::preflight_order::two_antigravity_starts_take_the_same_role_turn_before_preflight
  file=crates/ade-core/src/ipc/control/tests/account_plan/failed_answers/launch_roads/preflight_order.rs
  status=0
  cargo test "${args[@]}" --lib -- "$case" --exact --nocapture 2>&1 | tee control.log || status=$?
  [[ "$status" == 101 ]]
  grep -Fx 'running 1 test' control.log
  grep -F "$case' " control.log | grep -F -e "panicked at $file:" -e "panicked at ${file//\//\\}:"
  grep -F 'the first start must own the role while it asks' control.log
  grep -E '^test result: FAILED\. 0 passed; 1 failed;' control.log
  exit
fi

case=ipc::control::tests::account_plan::paid_sign_in::unpressed::a_start_that_is_asked_for_again_while_the_client_is_silent_starts_one_agent
for round in {1..10}; do
  printf '\nRound %s\n' "$round"
  cargo test "${args[@]}" --lib -- "$case" --exact --nocapture 2>&1 | tee round.log
  for road in NamedForANewAgent Resumed; do
    for same in true false; do
      grep -qF "$road, the same operation $same:" round.log
    done
  done
  grep -E '^test result: ok\. 1 passed; 0 failed;' round.log
done
