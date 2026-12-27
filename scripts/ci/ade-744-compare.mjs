import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const core = "crates/ade-core/src";
const lifecycle = "pty/lifecycle";
const fixture = "ipc/control/tests/account_plan/standing/limit_move/cut_turn.rs";
const tests = fixture.slice(0, -3).replaceAll("/", "::") + "::";
const saved = new Map();
const edits = new Map();
const disabled = (check) =>
  `(std::env::var("ADE_744_DISABLED_CHECK").as_deref() == Ok("${check}"))`;

function change(file, before, after) {
  const path = `${core}/${file}`;
  const original = saved.get(path) ?? readFileSync(path, "utf8");
  saved.set(path, original);
  const source = edits.get(path) ?? original;
  if (source.split(before).length !== 2)
    throw new Error(`Comparison anchor in ${file} must occur once: ${before}`);
  edits.set(path, source.replace(before, after));
}

const gates = `${lifecycle}/gates.rs`;
change(
  gates,
  "(_, Some(row)) if row.request.to.account_id.as_deref() == Some(account) => {",
  `(_, Some(row)) if row.request.to.account_id.as_deref() == Some(account)
    && (!${disabled("discard-return-after-restart")} || row.from_generation + 1 == process.generation) => {`,
);

const restart = "a_refused_cut_turn_return_stays_due_through_a_core_restart";
const notice = "a_failed_cut_turn_continuation_tells_the_person_once";

if (process.argv.includes("--check-anchors")) {
  console.log("Prepared the restart comparison.");
} else {
  if (process.env.GITHUB_ACTIONS !== "true")
    throw new Error("These fixture runs belong on hosted CI.");

  const failures = [];
  function run(check, suffix, expected) {
    const test = tests + suffix;
    console.log(`${check || "product"}: ${test}`);
    const args = [
      "test", "--locked", "-p", "ade-core", "--features", "sandbox", "--lib",
      test, "--", "--test-threads=1", "--nocapture", "--exact",
    ];
    const result = spawnSync("cargo", args, {
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
      env: {
        ...process.env,
        ADE_744_DISABLED_CHECK: check,
        ADE_744_TRACE_RESTART: "1",
      },
    });
    const output = (result.stdout ?? "") + (result.stderr ?? "");
    console.log(output);
    const matched = check
      ? result.status === 101 &&
        output.includes(`    ${test}`) &&
        output.includes("1 failed") &&
        output.includes(expected)
      : result.status === 0 && output.includes(`test ${test} ... ok`);
    if (result.error || !matched) {
      failures.push(result.error ?? new Error(`Unexpected ${check || "product"} result for ${test}`));
    }
  }

  try {
    run("", restart);
    run("", notice);
    for (const [path, replacement] of edits) writeFileSync(path, replacement);
    run(
      "discard-return-after-restart",
      restart,
      "waiting for the single return from the cut-turn handover",
    );
    if (failures.length) throw new AggregateError(failures, "Fixture comparisons failed");
  } finally {
    for (const [path, original] of saved) writeFileSync(path, original);
  }
}
