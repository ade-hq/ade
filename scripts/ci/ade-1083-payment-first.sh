#!/usr/bin/env bash
set -euo pipefail

arm=$1
phase=$2
args=(--locked -p ade-core --features test-loopback,sandbox)
account_plan=ipc::control::tests::account_plan
test_path=crates/ade-core/src/ipc/control/tests/account_plan

if [[ "$phase" == prepare ]]; then
  git diff --exit-code "$PRODUCT" -- crates contracts ui
  if [[ "$arm" == before ]]; then
    git restore --source="$BEFORE" -- \
      crates/ade-core/src/accounts/unknown_limit.rs \
      crates/ade-core/src/pty/lifecycle/{handovers,roles}.rs \
      ui/src/core/{payment-terms.ts,waiting-launch.ts,RoleTabHeader.tsx}
    node --input-type=module <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const roles = "crates/ade-core/src/pty/lifecycle/roles.rs";
const source = readFileSync(roles, "utf8");
const start = source.indexOf("        if is_person(&receipt.request.principal) && !resumes_plain {\n");
const end = source.indexOf("        launch.choice = ", start);
if (start < 0 || end < 0 || !source.slice(start, end).includes("payment_terms::Check::read(")) {
  throw Error("expected the first-start payment comparison");
}
writeFileSync(roles, source.slice(0, start) + source.slice(end));
const handovers = "crates/ade-core/src/pty/lifecycle/handovers.rs";
const code = readFileSync(handovers, "utf8");
const old = "            drop(_order);\n            let payment_check = payment_terms::Check::read(";
if (code.split(old).length !== 2) throw Error("expected the unlocked handover payment read");
writeFileSync(handovers, code.replace(old, [
  "            drop(_order);",
  "            #[cfg(test)]",
  '            self.pass_gate(&format!("{}/handover-payment", terminal.id));',
  "            let payment_check = payment_terms::Check::read(",
].join("\n")));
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

if [[ "$arm" == candidate ]]; then
  failed=0
  cargo test "${args[@]}" --lib -- "$account_plan::antigravity_press::" --nocapture || failed=1
  cargo test "${args[@]}" --lib -- "$account_plan::failed_answers::launch_roads::gate_proof::consent::" --nocapture || failed=1
  cargo test "${args[@]}" --lib -- "$account_plan::failed_answers::launch_roads::a_stop_during_the_handover_payment_read_prevents_relaunch" --exact --nocapture || failed=1
  exit "$failed"
fi

mkdir -p proof-logs
failed=0
expect_red() {
  local name="$account_plan::$1" file="$test_path/$2" anchor=$3 status=0 line
  line=$(awk -v needle="$anchor" '
    /assert_eq!\(/ { assertion = NR }
    index($0, needle) { print assertion }
  ' "$file")
  if [[ ! "$line" =~ ^[0-9]+$ ]]; then printf 'No unique assertion for %s\n' "$name"; failed=1; return; fi
  local log="proof-logs/${name##*::}.log"
  cargo test "${args[@]}" --lib -- "$name" --exact --nocapture 2>&1 | tee "$log" || status=$?
  [[ "$status" == 101 ]] || failed=1
  grep -Fx 'running 1 test' "$log" || failed=1
  grep -F "$name' " "$log" |
    grep -F -e "panicked at $file:$line:" -e "panicked at ${file//\//\\}:$line:" || failed=1
  grep -E '^test result: FAILED\. 0 passed; 1 failed;' "$log" || failed=1
}
for change in google_cloud_was_enabled extra_credits_were_enabled the_subscription_became_a_key; do
  expect_red "antigravity_press::a_persons_antigravity_press_asks_again_when_$change" antigravity_press.rs 'the changed terms need a new confirmation before launching'
done
expect_red antigravity_press::a_press_without_an_account_or_terms_cannot_start_on_google_cloud antigravity_press.rs 'the account chosen by the core needs payment confirmation before launching'
roads=failed_answers/launch_roads
expect_red "failed_answers::launch_roads::a_stop_during_the_handover_payment_read_prevents_relaunch" "$roads.rs" 'assert_eq!(reply["error"]["code"], "interrupted", "{reply}");'
expect_red "failed_answers::launch_roads::gate_proof::consent::missing_payment_terms_do_not_use_up_an_unknown_limit_offer" "$roads/gate_proof/consent.rs" 'the same offer still works'
expect_red "failed_answers::launch_roads::gate_proof::consent::outdated_payment_terms_do_not_use_up_an_unknown_limit_offer" "$roads/gate_proof/consent.rs" 'assert_eq!(refused["error"]["details"]["reason"], expected, "{refused}");'
exit "$failed"
