// Probe only: the standing cases in a loop, until four are red or fourteen minutes are over.
import { spawnSync } from "node:child_process";

const cargo = ["test", "--locked", "-p", "ade-core", "--features", "ade-core/sandbox", "--lib"];
const at = "ipc::control::tests::account_plan::standing";
if (spawnSync("cargo", [...cargo, "--no-run"], { stdio: "inherit" }).status !== 0) process.exit(1);
const run = (...args) =>
  spawnSync("cargo", [...cargo, "--", ...args], {
    encoding: "utf8",
    maxBuffer: 512 * 1024 * 1024,
    timeout: 600_000,
  }).stdout;
if (process.env.SUITE === "loop1") {
  for (let turn = 1; turn <= 5; turn += 1)
    for (const line of run(`${at}::probe_held`, "--show-output").split("\n"))
      if (/HELD|^test |panicked/.test(line)) console.log(`PROBE ${turn} ${line}`);
}
const until = Date.now() + 14 * 60_000;
let turns = 0;
let reds = 0;
while (Date.now() < until && reds < 4) {
  turns += 1;
  const out = run(at, "ipc::control::tests::matrix", `--test-threads=${process.env.THREADS}`);
  const result = out.match(/^test result: .*$/m)?.[0] ?? `NO RESULT ${out.slice(-2000)}`;
  console.log(`LOOP ${turns} ${result}`);
  const failed = out.match(/^test \S+ \.\.\. FAILED$/gm) ?? [];
  reds += failed.length;
  for (const one of failed) console.log(`RED ${turns} ${one}`);
  if (failed.length) console.log(out.slice(out.indexOf("\nfailures:\n")).slice(0, 400_000));
}
console.log(`TOTAL ${turns} loops, ${reds} red cases, ${process.env.THREADS} threads`);
