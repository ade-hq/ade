import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";

const base = "23229f14d7800b16a2e80a598ff207b72ffbf67a";
const core = "crates/ade-core/src";
const suite = "ipc/control/tests/account_plan/standing/stopped_work/refusal_letters";
const caseFile = `${core}/${suite}.rs`;
const module = suite.replaceAll("/", "::");
const cases = [
  "a_mixed_plan_stop_letter_names_the_claude_key_at_turn_end",
  "a_mixed_plan_stop_letter_names_the_claude_key_at_the_prompt",
  "a_mixed_plan_stop_letter_has_no_spare_when_only_codex_is_left",
  "a_mixed_legacy_list_stop_letter_names_the_claude_key",
];
const unknown = "The reason why no other account took it is not known.";
const baseline = process.argv[2] === "baseline";
const line = readFileSync(caseFile, "utf8")
  .split("\n")
  .findIndex((text) => text.trim() === "told[0].1.contains(reason),");
if (line < 1) throw new Error("Missing the letter assertion");

if (baseline) {
  for (const args of [
    ["fetch", "--depth=1", "origin", base],
    ["restore", `--source=${base}`, "--", `${core}/pty/lifecycle/managed_plan.rs`, `${core}/pty/lifecycle/moves.rs`],
  ]) {
    const result = spawnSync("git", args, { stdio: "inherit" });
    if (result.status !== 0) throw new Error(`Git ${args[0]} failed`);
  }
}

let failure = false;
for (const name of cases) {
  console.log(`${baseline ? "Baseline" : "Candidate"}: ${name}`);
  const args = ["test", "--locked", "-p", "ade-core", "--features", "sandbox",
    "--lib", `${module}::${name}`, "--", "--exact", "--nocapture"];
  const result = spawnSync("cargo", args, { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
  process.stdout.write(result.stdout ?? "");
  process.stderr.write(result.stderr ?? "");
  if (result.error || result.signal) throw new Error(String(result.error ?? result.signal));
  const out = `${result.stdout}\n${result.stderr}`.replaceAll("\r", "").replaceAll("\\", "/");
  const ran = baseline
    ? result.status === 101 &&
      out.includes("test result: FAILED. 0 passed; 1 failed; 0 ignored;") &&
      out.includes(`${caseFile}:${line}:`) &&
      out.includes(unknown)
    : result.status === 0 && out.includes("test result: ok. 1 passed; 0 failed; 0 ignored;");
  if (!ran) {
    console.error(`Missing the expected ${baseline ? "letter assertion failure" : "pass"} for ${name}`);
    failure = true;
  }
}
process.exitCode = failure ? 1 : 0;
