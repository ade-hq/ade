#!/usr/bin/env bash
set -euo pipefail

arm=$1
phase=$2
args=(--locked -p ade-core --features test-loopback,sandbox)

if [[ "$phase" == prepare ]]; then
  git diff --exit-code "$PRODUCT" -- crates contracts ui
  if [[ "$arm" != candidate ]]; then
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
  fi
  if [[ "$arm" == without-start-turn ]]; then
    file=crates/ade-core/src/ipc/control/tests/account_plan/paid_sign_in/unpressed.rs
    node --input-type=module - "$file" <<'JS'
import { readFileSync, writeFileSync } from "node:fs";

const file = process.argv[2];
const source = readFileSync(file, "utf8");
const former = "async fn a_start_that_is_asked_for_again_while_the_client_is_silent_starts_one_agent() {\n    for road in [Road::NamedForANewAgent, Road::Resumed] {";
const reordered = former.replace("Road::NamedForANewAgent, Road::Resumed", "Road::Resumed, Road::NamedForANewAgent");
if (source.split(former).length !== 2) throw Error("expected one duplicate-start loop");
writeFileSync(file, source.replace(former, reordered));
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
  cargo clippy "${args[@]}" --tests -- -D warnings
  exit
fi
[[ "$phase" == cases ]]

case=ipc::control::tests::account_plan::paid_sign_in::unpressed::a_start_that_is_asked_for_again_while_the_client_is_silent_starts_one_agent
mkdir -p proof-logs

if [[ "$arm" == candidate ]]; then
  for round in {1..10}; do
    log="proof-logs/round-$round.log"
    printf 'Round %s of 10\n' "$round"
    cargo test "${args[@]}" --lib -- "$case" --exact --nocapture 2>&1 | tee "$log"
    grep -E '^test result: ok\. 1 passed; 0 failed;' "$log"
    for road in NamedForANewAgent Resumed; do
      for same in true false; do
        grep -qF "$road, the same operation $same: asked 1," "$log"
      done
    done
  done
  exit
fi

file=crates/ade-core/src/ipc/control/tests/account_plan/paid_sign_in/unpressed.rs
line=$(grep -nF 'assert_eq!(asked, 1, "{road:?}, the same operation {same}");' "$file" | cut -d: -f1)
[[ "$line" =~ ^[0-9]+$ ]]
case "$arm" in
  without-start-turn) road=NamedForANewAgent; unaffected=Resumed ;;
  without-relaunch-turn) road=Resumed; unaffected=NamedForANewAgent ;;
  *) exit 2 ;;
esac
log=proof-logs/control.log
status=0
cargo test "${args[@]}" --lib -- "$case" --exact --nocapture 2>&1 | tee "$log" || status=$?
[[ "$status" == 101 ]]
grep -F "$case' " "$log" |
  grep -F -e "panicked at $file:$line:" -e "panicked at ${file//\//\\}:$line:"
grep -E "$road, the same operation (true|false): asked 2," "$log"
for same in true false; do
  grep -F "$unaffected, the same operation $same: asked 1," "$log"
done
grep -Eq '^ *left: 2[[:space:]]*$' "$log"
grep -Eq '^ *right: 1[[:space:]]*$' "$log"
grep -E '^test result: FAILED\. 0 passed; 1 failed;' "$log"
