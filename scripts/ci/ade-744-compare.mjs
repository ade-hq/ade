import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const gate = "crates/ade-core/src/pty/lifecycle/gates.rs";
const original = readFileSync(gate, "utf8");
const anchor = "(_, Some(row)) if row.request.to.account_id.as_deref() == Some(account) => {";
if (original.split(anchor).length !== 2)
  throw new Error("Expected exactly one failback marker check");
const control = original.replace(
  anchor,
  `(_, Some(row)) if row.request.to.account_id.as_deref() == Some(account)
      && row.from_generation + 1 == process.generation => {`,
);

if (process.argv.includes("--check-anchor")) {
  console.log("The restart control's failback marker anchor is unique.");
} else {
  if (process.env.GITHUB_ACTIONS !== "true")
    throw new Error("These fixture runs belong on hosted CI.");

  const test =
    "ipc::control::tests::account_plan::standing::limit_move::cut_turn::" +
    "a_refused_cut_turn_return_stays_due_through_a_core_restart";
  const run = () => {
    const result = spawnSync(
      "cargo",
      ["test", "--locked", "-p", "ade-core", "--features", "sandbox", "--lib", test,
        "--", "--test-threads=1", "--nocapture", "--exact"],
      { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
    );
    if (result.error) throw result.error;
    const output = ((result.stdout ?? "") + (result.stderr ?? "")).replaceAll("\r\n", "\n");
    console.log(output);
    return { status: result.status, output };
  };

  console.log(`Product: ${test}`);
  const product = run();
  let removedMarker;
  try {
    writeFileSync(gate, control);
    console.log(`discard-return-after-restart: ${test}`);
    removedMarker = run();
  } finally {
    writeFileSync(gate, original);
  }

  if (product.status !== 0 || !product.output.includes(`test ${test} ... ok`))
    throw new Error("The unmodified restart case must pass");
  if (
    removedMarker.status !== 101 ||
    !removedMarker.output.includes(`test ${test}`) ||
    !removedMarker.output.includes(`    ${test}\n`) ||
    !removedMarker.output.includes("1 failed") ||
    !removedMarker.output.includes("waiting for the single return from the cut-turn handover")
  )
    throw new Error("The restart control must fail at the single return assertion");
  console.log("The restart case passed and the discarded marker failed at the single return assertion.");
}
