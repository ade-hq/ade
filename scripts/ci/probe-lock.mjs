// Probe only: the repaired cases in a loop, with CI's own commands and number of threads, and each
// repair against the fault it is there for.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, rmSync } from "node:fs";
import { cpus } from "node:os";

const suite = process.env.SUITE;
const at = "ipc::control::tests::account_plan::standing";
const held = `${at}::probe_a_save_around_the_helper`;
const order = `${at}::standing_roles_are_read_once_beside_their_sessions_with_the_switch_or_without_it`;
const control = [
  "-p",
  "ade-core",
  "-p",
  "ade-desktop",
  "--features",
  "ade-core/sandbox",
];
const loopback = ["-p", "ade-core", "--features", "test-loopback,sandbox"];
const standing = [
  at,
  "ipc::control::tests::matrix",
  "--skip",
  "::probe_a_save",
];
const whole = ["ipc::control", "--skip", "::probe_a_save"];
const tasks = ["tasks::", "ipc::control", "--skip", "::probe_a_save"];
// The packages, then: what is planted, the filters, the most minutes and the most turns.
const plans = {
  repaired: [
    ["-p", "ade-core", "--features", "ade-core/sandbox"],
    [["", standing, 17, 99]],
  ],
  whole: [control, [["", whole, 21, 99]]],
  loopback: [loopback, [["", tasks, 21, 99]]],
  proof: [
    ["-p", "ade-core", "--features", "ade-core/sandbox"],
    [
      ["unlocked", [held], 9, 5],
      ["", [held], 9, 5],
      ["late-ask,old-order", [order], 9, 10],
      ["late-ask", [order], 9, 10],
      ["old-order", [order], 9, 5],
      ["", [order], 9, 5],
      ["asks-again", [order], 9, 3],
      ["old-proof", [order], 9, 3],
      ["no-minute", [order], 9, 3],
    ],
  ],
};
const [packages, runs] = plans[suite];
const cargo = ["test", "--locked", ...packages, "--lib"];
if (
  spawnSync("cargo", [...cargo, "--no-run"], { stdio: "inherit" }).status !== 0
)
  process.exit(1);
console.log(`START ${suite}, ${cpus().length} processors`);
const notes = `${process.env.RUNNER_TEMP}/probe-notes`;
for (const [probe, filters, minutes, most] of runs) {
  const until = Date.now() + minutes * 60_000;
  let [turns, reds, lost] = [0, 0, 0];
  while (Date.now() < until && turns < most) {
    turns += 1;
    rmSync(notes, { force: true });
    const out = spawnSync("cargo", [...cargo, "--", ...filters], {
      encoding: "utf8",
      env: { ...process.env, ADE_PROBE: probe, ADE_PROBE_FILE: notes },
      maxBuffer: 512 * 1024 * 1024,
      timeout: 900_000,
    }).stdout;
    const results = out.match(/^test result: .*$/gm) ?? [
      `NO RESULT ${out.slice(-3000)}`,
    ];
    console.log(`LOOP ${turns} [${probe}] ${results.join(" | ")}`);
    const undone = existsSync(notes)
      ? readFileSync(notes, "utf8").trim().split("\n")
      : [];
    lost += undone.length;
    for (const one of undone) console.log(`UNDONE ${turns} ${one}`);
    const failed = out.match(/^test \S+ \.\.\. FAILED$/gm) ?? [];
    reds += failed.length;
    for (const one of failed) console.log(`RED ${turns} ${one}`);
    if (failed.length)
      console.log(out.slice(out.indexOf("\nfailures:\n")).slice(0, 150_000));
  }
  console.log(
    `TOTAL ${suite} [${probe}] ${turns} loops, ${reds} red cases, ${lost} undone writes`,
  );
}
