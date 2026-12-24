// Probe only: runs the standing and matrix cases with each mistake put in, looking every 50 ms and
// every second, and prints which cases are red. Without a mistake it runs them five times.
import { spawnSync } from "node:child_process";

const cargo = ["test", "--locked", "-p", "ade-core", "--features", "ade-core/sandbox", "--lib"];
const paths = ["ipc::control::tests::account_plan::standing", "ipc::control::tests::matrix"];
const build = spawnSync("cargo", [...cargo, "--no-run"], { stdio: "inherit" });
if (build.status !== 0) process.exit(1);
const mistakes = process.argv.slice(2);
const runs = mistakes.length
  ? mistakes.flatMap((name) => ["50", "1000"].map((tick) => [name, tick]))
  : Array.from({ length: 5 }, () => ["none", "50"]);
let unreadable = 0;
for (const [name, tick] of runs) {
  const began = Date.now();
  const { stdout, stderr } = spawnSync("cargo", [...cargo, "--", ...paths], {
    encoding: "utf8",
    env: { ...process.env, ADE_PROBE: name, ADE_PROBE_TICK: tick },
    maxBuffer: 512 * 1024 * 1024,
    timeout: 600_000,
  });
  const result = stdout.match(/^test result: .*$/m)?.[0];
  if (!result) {
    unreadable += 1;
    console.log(`PROBE ${name} ${tick} NO RESULT\n${stdout.slice(-3000)}\n${stderr.slice(-3000)}`);
    continue;
  }
  const red = stdout.slice(stdout.lastIndexOf("\nfailures:\n")).match(/^ {4}ipc::\S+$/gm) ?? [];
  console.log(`PROBE ${name} ${tick} ${Math.round((Date.now() - began) / 1000)} s ${result}`);
  for (const one of red) console.log(`RED ${name} ${tick} ${one.trim()}`);
  for (const text of stdout.match(/^thread '.*' panicked at .*\n.*$/gm) ?? [])
    console.log(`WHY ${name} ${tick} ${text.replace("\n", " | ").slice(0, 400)}`);
}
process.exit(unreadable ? 1 : 0);
