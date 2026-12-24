// Probe only: each planted mistake against today's case and its older versions, then loops of the
// changed cases with CI's own commands and number of threads.
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, rmSync } from "node:fs";
import { cpus } from "node:os";

const suite = process.env.SUITE;
const at = "ipc::control::tests::account_plan::standing";
const now = `${at}::standing_roles_are_read_once_beside_their_sessions_with_the_switch_or_without_it`;
const [main, before] = [`${at}::probe_main_case`, `${at}::probe_634_case`];
const moves = `${at}::stopped_work::own_stops::an_agent_that_the_core_moves_on_is_not_told_as_stopped`;
const sockets = "supervisor::dispatch_tests::pty_socket";
const size = `${sockets}::native_terminal_size_input_the_queue_refuses_does_not_claim_the_size`;
const old = `${sockets}::probe_634_size`;
const core = ["-p", "ade-core", "--features", "ade-core/sandbox"];
const library = [
  "-p",
  "ade-core",
  "-p",
  "ade-desktop",
  "--features",
  "ade-core/sandbox",
];
const skip = ["--skip", "::probe_"];
const each = (probes, filters, turns) =>
  probes.flatMap((probe) =>
    filters.map((filter) => [probe, [filter], 5, turns]),
  );
// The packages, then: what is planted, the filters, the most minutes and the most turns.
const plans = {
  proof: [
    core,
    [
      ...each(["told-before-move"], [moves], 3),
      ...each([""], [moves], 5),
      ...each(
        ["reads-twice-first", "reads-twice", "asks-twice", "asks-again"],
        [now, before, main],
        3,
      ),
      ...each(["old-proof", "no-minute"], [now], 3),
      ...each(["late-ask", ""], [now], 10),
    ],
  ],
  size: [
    core,
    [
      ...each(
        ["claims-size", "claims-unsized", "claims-silent", "withholds"],
        [size, old],
        3,
      ),
      ...each([""], [size], 10),
    ],
  ],
  standing: [core, [["", [at, "ipc::control::tests::matrix", ...skip], 22, 99]]],
  sockets: [core, [["", [sockets, ...skip], 15, 40]]],
  library: [library, [["", ["--skip", "ipc::control", ...skip], 24, 9]]],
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
  const what = `[${probe}] ${filters[0].split("::").at(-1)}`;
  const until = Date.now() + minutes * 60_000;
  let [turns, reds] = [0, 0];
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
    console.log(`LOOP ${turns} ${what} ${results.join(" | ")}`);
    if (existsSync(notes))
      for (const one of readFileSync(notes, "utf8").trim().split("\n"))
        console.log(`NOTE ${turns} ${one}`);
    const failed = out.match(/^test \S+ \.\.\. FAILED$/gm) ?? [];
    reds += failed.length;
    for (const one of failed) console.log(`RED ${turns} ${one}`);
    if (failed.length)
      console.log(out.slice(out.indexOf("\nfailures:\n")).slice(0, 20_000));
  }
  console.log(`TOTAL ${suite} ${what}: ${turns} loops, ${reds} red cases`);
}
