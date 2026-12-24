// Probe only: the standing cases in a loop, with CI's own number of threads. After each loop it says
// which cases were red and which writes of the test helpers the core undid.
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, readFileSync, rmSync } from "node:fs";
import { cpus } from "node:os";

const base = "4c9c752bda6e4e2ddfe49ab081f98dd6c637e213";
const suite = process.env.SUITE;
const standing = [
  "ipc::control::tests::account_plan::standing",
  "ipc::control::tests::matrix",
];
const plans = {
  base: [["", 21, 99]],
  "old-tick": [["unlocked,old-tick", 21, 99]],
  head: [["unlocked", 16, 99]],
  repaired: [["", 16, 99]],
  whole: [["", 20, 99]],
  wide: [
    ["unlocked,slow", 9, 4],
    ["slow", 12, 8],
  ],
};
const git = (...args) => execFileSync("git", args, { stdio: "inherit" });
if (suite === "base") {
  git("fetch", "--depth=1", "origin", base);
  git("checkout", base, "--", "crates", "Cargo.toml", "Cargo.lock");
  git("diff", "--exit-code", base, "--", "crates", "Cargo.toml", "Cargo.lock");
}
const whole = suite === "whole";
const cargo = [
  "test",
  "--locked",
  "-p",
  "ade-core",
  ...(whole ? ["-p", "ade-desktop"] : []),
];
cargo.push("--features", "ade-core/sandbox", "--lib");
const filters = whole ? ["ipc::control"] : standing;
if (
  spawnSync("cargo", [...cargo, "--no-run"], { stdio: "inherit" }).status !== 0
)
  process.exit(1);
console.log(`START ${suite}, ${cpus().length} processors`);
const notes = `${process.env.RUNNER_TEMP}/probe-notes`;
for (const [probe, minutes, most] of plans[suite]) {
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
