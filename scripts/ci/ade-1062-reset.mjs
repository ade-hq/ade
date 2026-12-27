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
change(
  gates,
  "end > reset.saturating_add(RESET_WINDOW_TOLERANCE_MS)",
  `(${condition("no-lower")} || end > reset.saturating_add(RESET_WINDOW_TOLERANCE_MS))`,
);
change(
  gates,
  "&& end\n                        <= read_at",
  `&& (${condition("no-upper")} || end
                        <= read_at`,
);
change(
  gates,
  ".saturating_add(RESET_WINDOW_TOLERANCE_MS)\n            })",
  ".saturating_add(RESET_WINDOW_TOLERANCE_MS))\n            })",
);
change(
  gates,
  "observed.name != window || observed.reached",
  `(!(${condition("wrong-window")}) && observed.name != window) || observed.reached`,
);
change(
  gates,
  "let Some(length) = gate::length_ms(observed).filter(|length| *length > 0) else {",
  `let length = gate::length_ms(observed).filter(|length| *length > 0);
        let Some(length) = length.or_else(||
            (${condition("no-length")}).then_some(604_800_000)) else {`,
);

const accountPlan = "ipc::control::tests::account_plan::";
const unit = "pty::lifecycle::gates::reset_tests::";
const idle = `${accountPlan}failback_reset::the_agent_returns_after_an_idle_claude_reading_without_a_reset_time`;
const fractional = `${accountPlan}failback_reset::a_claude_prompt_stop_400_ms_from_the_window_end_can_return_after_reset`;
const later = `${accountPlan}a_later_window_with_room_does_not_prove_the_departure_reset`;
const proof = `${unit}only_a_fresh_plausible_reading_of_the_departure_window_proves_its_reset`;
const codex = `${unit}codex_reset_proof_allows_seconds_of_drift_but_requires_a_known_length`;
const controls = [
  ["old-proof", idle, "the selected Claude generation started"],
  ["old-proof", fractional, "the selected Claude generation started"],
  ["old-stop", fractional, "the prompt's fractional window"],
  ["no-upper", later, "recv_timeout(Duration::from_millis(500))"],
  ["no-lower", proof, "the old window in a fresh reading"],
  ["wrong-window", proof, "a different window in a fresh reading"],
  ["no-length", codex, "Codex did not give the window length"],
];
const product = [
  [idle, true],
  [fractional, true],
  [later, true],
  [unit, false],
  [accountPlan, false],
];

function run(test, exact, control = "", expected = "") {
  const result = spawnSync(
    "cargo",
    [
      "test", "--locked", "-p", "ade-core", "--features", "sandbox",
      "--lib", test, "--", "--test-threads=1", "--nocapture",
      ...(exact ? ["--exact"] : []),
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
    : result.status === 0 &&
      (exact ? output.includes(`test ${test} ... ok`) : !output.includes("0 passed; 0 failed"));
  console.log(`${control || "product"}: ${test}: ${proved ? "as expected" : "unexpected result"}`);
  return proved;
}

if (process.argv.includes("--check-anchors")) {
  console.log(`Prepared ${controls.length} control runs in ${mutants.size} files.`);
} else {
  if (process.env.GITHUB_ACTIONS !== "true") throw new Error("Hosted CI only.");
  let passed = true;
  for (const [test, exact] of product) {
    if (!run(test, exact)) passed = false;
  }
  try {
    for (const [path, source] of mutants) writeFileSync(path, source);
    for (const [control, test, expected] of controls) {
      if (!run(test, true, control, expected)) passed = false;
    }
  } finally {
    for (const [path, source] of original) writeFileSync(path, source);
  }
  if (!passed) process.exitCode = 1;
}
