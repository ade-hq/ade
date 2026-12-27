import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const moves = "crates/ade-core/src/pty/lifecycle/moves.rs";
const gates = "crates/ade-core/src/pty/lifecycle/gates.rs";
const methods = "ipc::control::tests::account_plan::standing::limit_move::cut_turn::";
const silent = "a_refused_cut_turn_return_stays_due_through_a_core_restart";
const ordinary = "an_ordinary_return_goes_back_once_after_a_silent_codex_restart";
const positives = [
  silent,
  ordinary,
  "a_silent_codex_restart_waits_for_the_claude_reset_before_returning",
  "disabling_the_plan_holds_a_return_after_a_silent_codex_restart",
  "owner_input_holds_a_return_after_a_silent_codex_restart",
  "an_owner_stop_holds_a_return_after_a_silent_codex_restart",
  "a_cut_turn_return_after_restart_waits_for_the_resumed_codex_turn",
];

function removal(path, anchor, replacement) {
  const original = readFileSync(path, "utf8");
  if (original.split(anchor).length !== 2) throw new Error(`Expected one anchor in ${path}`);
  return { path, original, changed: original.replace(anchor, replacement) };
}

const oldIdleCheck = removal(
  moves,
  "                || (input.is_none() && codex_binding::recovered_at_turn_boundary(adapter))\n",
  "",
);
const discardedReturn = removal(
  gates,
  "(_, Some(row)) if row.request.to.account_id.as_deref() == Some(account) => {",
  "(_, Some(row)) if row.request.to.account_id.as_deref() == Some(account)\n" +
    "                       && row.from_generation + 1 == process.generation => {",
);

function run(name) {
  const result = spawnSync(
    "cargo",
    [
      "test", "--locked", "-p", "ade-core", "--features", "sandbox", "--lib",
      methods + name, "--", "--test-threads=1", "--nocapture", "--exact",
    ],
    { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
  );
  if (result.error) throw result.error;
  const output = ((result.stdout ?? "") + (result.stderr ?? "")).replaceAll("\r\n", "\n");
  console.log(output);
  return { status: result.status, output };
}

const failures = [];
function product(name) {
  console.log(`Product: ${name}`);
  const { status, output } = run(name);
  if (status !== 0 || !output.includes("test result: ok. 1 passed; 0 failed")) {
    failures.push(`Product failed: ${name}`);
  } else if (
    name === silent &&
    !output.includes("after return generation=4 visible=false account_return_delay=null")
  ) {
    failures.push("The returned Claude tab did not clear account_return_delay");
  }
}

function control(label, change, names) {
  try {
    writeFileSync(change.path, change.changed);
    for (const name of names) {
      console.log(`Control ${label}: ${name}`);
      const { status, output } = run(name);
      const route = name === ordinary ? "ordinary" : "cut-turn";
      if (
        status !== 101 ||
        !output.includes(`    ${methods}${name}\n`) ||
        !output.includes(`waiting for the single return from the ${route} handover`)
      ) {
        failures.push(`${label} did not reach the single return assertion: ${name}`);
      } else if (label === "old-idle-check" && name === silent) {
        const proof = output.split("\n").find((line) =>
          line.includes("first eligible look generation=3 visible=false account_return_delay="),
        );
        if (!proof?.includes('"kind":"retry"')) {
          failures.push("The unchanged idle check did not publish a delayed retry");
        }
      }
    }
  } finally {
    writeFileSync(change.path, change.original);
  }
}

if (process.argv.includes("--check-anchor")) {
  console.log("Both comparison anchors are unique.");
} else {
  if (process.env.GITHUB_ACTIONS !== "true") throw new Error("Run fixture cases on hosted CI.");
  for (const name of positives) product(name);
  control("old-idle-check", oldIdleCheck, [silent, ordinary]);
  control("discard-return-after-restart", discardedReturn, [silent]);
  if (failures.length > 0) throw new Error(failures.join("\n"));
  console.log("All restart cases passed and all three controls reached their return assertions.");
}
