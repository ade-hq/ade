import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const base = process.env.ADE_1023_BASE;
const head = process.env.ADE_1023_PRODUCT;
assert(base && head);
const lifecycle = "crates/ade-core/src/pty/lifecycle";
const testModule =
  "ipc::control::tests::account_plan::failed_answers::launch_roads";
const routing = [`${lifecycle}/managed_plan/route.rs`, `${lifecycle}/roles.rs`];
const launchControls = [
  [
    "an_agents_new_session_reads_cold_antigravity_models_on_an_all_accounts_plan",
    "cold plan restart:",
  ],
  [
    "an_agent_relaunches_on_the_proved_saved_account_of_another_client",
    "proved saved account:",
  ],
  [
    "an_agent_asks_about_the_saved_account_before_stopping_the_running_client",
    "saved account payer question:",
  ],
];
const carry = "a_handover_keeps_the_proof_through_a_slow_stop_and_pack";
const changed =
  "a_handover_refuses_changed_credits_after_the_stop_and_keeps_the_conversation";

const git = (...args) => execFileSync("git", args, { stdio: "inherit" });
function run(stage, name, failure) {
  const test = `${testModule}::${name}`;
  const result = spawnSync(
    "cargo",
    [
      "test",
      "--locked",
      "-p",
      "ade-core",
      "--features",
      "test-loopback,sandbox",
      "--lib",
      "--",
      test,
      "--exact",
      "--nocapture",
    ],
    { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 },
  );
  if (result.error) throw result.error;
  const output = result.stderr + result.stdout;
  writeFileSync(`ade-1023-core-${stage}-${name}.log`, output);
  console.log(stage, test);
  console.log(output);
  if (!failure) {
    assert.equal(result.status, 0, test);
    assert(output.includes(`test ${test} ... ok`), test);
    assert(output.includes("test result: ok. 1 passed; 0 failed;"), test);
    return;
  }
  assert.notEqual(result.status, 0, `${test} passed on ${stage}`);
  assert(output.includes(`test ${test} ... FAILED`), test);
  assert(output.includes("test result: FAILED. 0 passed; 1 failed;"), test);
  assert.match(output, /panicked at .*launch_roads\.rs:\d+:\d+:/);
  assert(output.includes(failure), `${test} did not fail at ${failure}`);
  if (name === carry)
    assert(output.includes("antigravity_subscription_unverified"), test);
}

git("fetch", "--depth=1", "origin", base);
git("restore", "--source", base, "--worktree", "--", ...routing);
for (const [name, failure] of launchControls) run("base", name, failure);

git("restore", "--source", head, "--worktree", "--", ...routing);
for (const name of [...launchControls.map(([name]) => name), carry, changed])
  run("candidate", name);

const handovers = `${lifecycle}/handovers.rs`;
const source = readFileSync(handovers, "utf8");
const keep = `            if let Some(proof) = self.antigravity_pin.take() {
                proof
                    .carry(self.service, &account, &mut launch.plan)
                    .map_err(|cause| cause.error(&account.account.id))?;
            } else {
                pick.pin(self.service, &account, &mut launch.plan)?;
            }`;
assert.equal(source.split(keep).length, 2);
writeFileSync(
  handovers,
  source.replace(
    keep,
    `            let _ = self.antigravity_pin.take();
            pick.pin(self.service, &account, &mut launch.plan)?;`,
  ),
);
run("without-carry", carry, "handover carries the press proof:");
