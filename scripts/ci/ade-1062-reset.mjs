import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const gates = "crates/ade-core/src/pty/lifecycle/gates.rs";
const moves = "crates/ade-core/src/pty/lifecycle/moves.rs";
const original = new Map();
const mutants = new Map();
const condition = (name) =>
  `std::env::var("ADE_1062_CONTROL").as_deref() == Ok("${name}")`;

function change(path, before, after) {
  const base = original.get(path) ?? readFileSync(path, "utf8");
  original.set(path, base);
  const source = mutants.get(path) ?? base;
  if (source.split(before).length !== 2)
    throw new Error(`Expected a unique control anchor in ${path}: ${before}`);
  mutants.set(path, source.replace(before, after));
}

change(
  gates,
  "observed.resets_at.as_deref().is_none_or(|end| {",
  `if ${condition("old-proof")} {
            return observed.resets_at.as_deref().and_then(parse_limit_timestamp)
                .and_then(|end| end.checked_sub(length)) == Some(reset);
        }
        observed.resets_at.as_deref().is_none_or(|end| {`,
);
change(
  moves,
  "if client != AccountClient::ClaudeCode {\n        return None;\n    }\n    windows",
  `if client != AccountClient::ClaudeCode || ${condition("old-stop")} {
        return None;
    }
    windows`,
);
const accountPlan = "ipc::control::tests::account_plan::";
const cases = `${accountPlan}failback_reset::`;
const fractional = `${cases}a_claude_prompt_stop_400_ms_from_the_window_end_can_return_after_reset`;
const idle = `${cases}the_agent_returns_after_an_idle_claude_reading_without_a_reset_time`;
const tab = `${cases}the_tab_explains_the_return_checks_actual_wait_then_drops_it_after_return`;
const later = `${accountPlan}a_later_window_with_room_does_not_prove_the_departure_reset`;
const controls = [
  ["old-stop", fractional, "the prompt's fractional window"],
  ["old-proof", fractional, "Claude returned after the fractional reset"],
  ["old-proof", idle, "Claude returned after the undated reset"],
];

function run(test, control = "", expected = "") {
  const result = spawnSync(
    "cargo",
    [
      "test", "--locked", "-p", "ade-core", "--features", "sandbox",
      "--lib", test, "--", "--test-threads=1", "--nocapture", "--exact",
    ],
    {
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
      env: { ...process.env, ADE_1062_CONTROL: control },
    },
  );
  if (result.error) throw result.error;
  const output = (result.stdout ?? "") + (result.stderr ?? "");
  console.log(output);
  const proved = control
    ? result.status === 101 &&
      output.includes(`    ${test}`) &&
      output.includes("1 failed") &&
      output.includes(expected)
    : result.status === 0 && output.includes(`test ${test} ... ok`);
  console.log(`${control || "product"}: ${test}: ${proved ? "as expected" : "unexpected result"}`);
  return proved;
}

if (process.argv.includes("--check-anchors")) {
  console.log(`Prepared ${controls.length} control runs in ${mutants.size} files.`);
} else {
  if (process.env.GITHUB_ACTIONS !== "true") throw new Error("Hosted CI only.");
  let passed = true;
  for (const test of [fractional, idle, tab, later]) {
    if (!run(test)) passed = false;
  }
  try {
    for (const [path, source] of mutants) writeFileSync(path, source);
    for (const [control, test, expected] of controls) {
      if (!run(test, control, expected)) passed = false;
    }
  } finally {
    for (const [path, source] of original) writeFileSync(path, source);
  }
  if (!passed) process.exitCode = 1;
}
