// Probe (ADE-750), never merged. One break of the product at a time, and the cases of goes_on.rs
// that turn red with it. `node breaks-750.mjs check` only proves that every break applies once.
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const core = "crates/ade-core/src";
const recovery = `${core}/pty/lifecycle/roles/recovery.rs`;
const relaunch = `${core}/pty/lifecycle/moves/relaunch.rs`;
const duty = `${core}/supervisor/duty.rs`;
const question = `${core}/accounts/claude_question.rs`;
const bound = "a_restart_brings_back_no_agent_that_waited_at_a_bound";
const one = "one_answer_brings_every_agent_of_an_account_back";
const goesOn = "agents_go_on_after_a_restart_by_numbers_without_a_time";
const slow = "a_person_starts_and_stops_agents_while_the_client_is_asked";
const moved = "a_person_starts_and_stops_agents_while_a_relaunch_asks";
const breaks = [
  [
    "limit",
    duty,
    "&& !store.recovery_mark(terminal, generation)?.at_limit",
    "",
    bound,
  ],
  [
    "ceiling",
    duty,
    ".is_some_and(|adapter| !adapter.stopped_by_plan())",
    ".is_some()",
    bound,
  ],
  // The picker and the check before the spawn both read this gate.
  [
    "new start",
    `${core}/accounts/gate/managed.rs`,
    "if vendor.state == LimitGateState::Unknown && !capabilities.plan_may_choose {",
    "if vendor.state == LimitGateState::Unknown {",
    goesOn,
  ],
  [
    "full window",
    recovery,
    'return replace(wait("limit", reset, reset.is_some()));',
    'let _ = reset;\n return replace(wait("reading", None, false));',
    "a_full_window_without_a_time_makes_an_agent_wait_for_its_reset",
  ],
  [
    "line",
    `${core}/supervisor/continuation.rs`,
    "        undated,\n    )?;",
    "        undated && false,\n    )?;",
    "an_agent_in_the_dialogue_that_goes_on_this_way_gets_its_line",
  ],
  [
    "one answer",
    question,
    "start == Start::Again\n                && (self",
    "false && start == Start::Again\n                && (self",
    one,
  ],
  [
    "status",
    question,
    "Asked::Said(Some(Said::Named | Said::Fresh), _) if start == Start::Again => {",
    "Asked::Said(Some(Said::Named | Said::Fresh), _) if false && start == Start::Again => {",
    one,
  ],
  [
    "billing",
    `${core}/accounts/billing_route.rs`,
    "fn claude_config(fs: &dyn HomeFs, root: &Path, file: &str) -> bool {\n",
    "fn claude_config(fs: &dyn HomeFs, root: &Path, file: &str) -> bool {\n    if true {\n        return true;\n    }\n",
    "an_agent_whose_account_would_now_pay_does_not_come_back",
  ],
  [
    "lock",
    recovery,
    "            heard.answer(service, question);\n",
    "            let held = self.project_role_operations(&episode.project_id);\n            let _held = held.lock().unwrap();\n            heard.answer(service, question);\n",
    slow,
  ],
  [
    "relaunch lock",
    relaunch,
    "                    self.ask_target(launch)?;\n",
    "                    let _held = operations.lock().unwrap();\n                    self.ask_target(launch)?;\n",
    moved,
  ],
  [
    "relaunch stop",
    relaunch,
    "if stopped && asked.is_some_and(|(_, before)| !before) {",
    "if false && stopped && asked.is_some_and(|(_, before)| !before) {",
    moved,
  ],
  [
    "beside",
    recovery,
    "let _ = service.read_limits_for_start(&account);",
    "let _ = service.read_account_limits(&account);",
    "an_agent_that_crashed_beside_an_idle_one_goes_on_after_one_question",
  ],
];

const only = process.argv[2] === "check";
const named = only ? undefined : process.argv[2];
const args =
  "test --locked -p ade-core --features sandbox --lib account_plan::standing::goes_on".split(
    " ",
  );
const run = () => {
  const { stdout, stderr } = spawnSync("cargo", args, {
    encoding: "utf8",
    maxBuffer: 1 << 28,
    env: { ...process.env, CARGO_INCREMENTAL: "1" },
  });
  const red = [...stdout.matchAll(/^test .*::(\w+) \.\.\. FAILED$/gm)].map(
    (match) => match[1],
  );
  const result = stdout.match(/^test result:.*$/m)?.[0] ?? "NO RESULT";
  return { stdout, stderr, red, result };
};
let wrong = 0;
if (!only) {
  const control = run();
  console.log(`BREAK750 control: ${control.result} ${control.red}`);
  if (!control.result.startsWith("test result: ok")) {
    console.log(control.stderr.slice(-6000), control.stdout.slice(-20000));
    process.exit(1);
  }
}
for (const [name, file, from, to, expected] of breaks) {
  if (named && name !== named) continue;
  const before = readFileSync(file, "utf8");
  if (before.split(from).length !== 2) {
    console.log(
      `BREAK750 ${name}: applies ${before.split(from).length - 1} times`,
    );
    wrong += 1;
    continue;
  }
  if (only) continue;
  writeFileSync(
    file,
    before.replace(from, () => to),
  );
  const { stdout, stderr, red, result } = run();
  writeFileSync(file, before);
  const good = red.includes(expected);
  wrong += good ? 0 : 1;
  console.log(
    `BREAK750 ${name}: ${good ? "caught" : "NOT CAUGHT"}, red: ${red}; ${result}`,
  );
  for (const line of stdout.matchAll(/panicked at .*\n.*(\n.*){0,3}/g))
    console.log(line[0]);
  if (result === "NO RESULT") console.log(stderr.slice(-4000));
}
console.log(
  `BREAK750 end: ${named ?? breaks.length + " breaks"}, ${wrong} not as expected`,
);
process.exit(wrong ? 1 : 0);
