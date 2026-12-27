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
const test = "ipc::control::tests::account_plan::failback_reset::a_claude_prompt_stop_400_ms_from_the_window_end_can_return_after_reset";
const controls = [
  ["old-stop", "the prompt's fractional window"],
  ["old-proof", "the selected Claude generation started"],
];

function run(control = "", expected = "") {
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
  let passed = run();
  try {
    for (const [path, source] of mutants) writeFileSync(path, source);
    for (const [control, expected] of controls) {
      if (!run(control, expected)) passed = false;
    }
  } finally {
    for (const [path, source] of original) writeFileSync(path, source);
  }
  if (!passed) process.exitCode = 1;
}
