import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const gates = "crates/ade-core/src/pty/lifecycle/gates.rs";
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
const later = `${accountPlan}a_later_window_with_room_does_not_prove_the_departure_reset`;
const proof = `${unit}only_a_fresh_plausible_reading_of_the_departure_window_proves_its_reset`;
const codex = `${unit}codex_reset_proof_allows_seconds_of_drift_but_requires_a_known_length`;
const controls = new Map([
  ["no-upper", [later, "recv_timeout(Duration::from_millis(500))"]],
  ["no-lower", [proof, "the old window in a fresh reading"]],
  ["wrong-window", [proof, "a different window in a fresh reading"]],
  ["no-length", [codex, "Codex did not give the window length"]],
]);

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
  console.log(`Prepared ${controls.size} control runs in ${mutants.size} files.`);
} else {
  if (process.env.GITHUB_ACTIONS !== "true") throw new Error("Hosted CI only.");
  const control = process.argv[2];
  const selected = controls.get(control);
  if (!selected) throw new Error(`Unknown comparison: ${control}`);
  const [test, expected] = selected;
  let passed = run(test);
  try {
    for (const [path, source] of mutants) writeFileSync(path, source);
    if (!run(test, control, expected)) passed = false;
  } finally {
    for (const [path, source] of original) writeFileSync(path, source);
  }
  if (!passed) process.exitCode = 1;
}
