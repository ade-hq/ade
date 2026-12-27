import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const base = "f8a61ae689dca56b57596cbd9be90ec6fede7034";
const core = "crates/ade-core/src";
const suite = "ipc/control/tests/account_plan/standing/stopped_work/refusal_letters";
const caseFile = `${core}/${suite}.rs`;
const module = suite.replaceAll("/", "::");
const paused = [
  "a_stop_letter_at_turn_end_on_a_paused_project_does_not_claim_no_room",
  "a_stop_letter_at_the_prompt_on_a_paused_project_does_not_claim_no_room",
];
const args = ["test", "--locked", "-p", "ade-core", "--features", "sandbox"];
let failure = false;

function git(...args) {
  const result = spawnSync("git", args, { encoding: "utf8" });
  if (result.status !== 0) throw new Error(result.stderr || "Git did not complete");
  return result.stdout.trim();
}

function test(target, selector, exact = true) {
  console.log(selector);
  const result = spawnSync(
    "cargo",
    [...args, ...target, selector, "--", ...(exact ? ["--exact"] : []), "--nocapture"],
    { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
  );
  process.stdout.write(result.stdout ?? "");
  process.stderr.write(result.stderr ?? "");
  if (result.error || result.signal) throw new Error(String(result.error ?? result.signal));
  return {
    status: result.status,
    out: ((result.stdout ?? "") + "\n" + (result.stderr ?? "")).replaceAll("\r", ""),
  };
}

function requirePass(target, selector, count, exact) {
  const result = test(target, selector, exact);
  if (
    result.status !== 0 ||
    !result.out.includes(`test result: ok. ${count} passed; 0 failed; 0 ignored;`)
  ) {
    console.error(`Expected ${count} passing cases for ${selector}`);
    failure = true;
  }
}

if (process.argv[2] === "baseline") {
  git("fetch", "--depth=1", "origin", base);
  const product = git("diff", "--name-only", base, "HEAD", "--", core)
    .split("\n")
    .filter((path) => path && path !== caseFile);
  git("restore", `--source=${base}`, "--", ...product);
  const source = readFileSync(caseFile, "utf8");
  const shared = '#[tokio::test(flavor = "multi_thread", worker_threads = 2)]\n';
  const start = source.indexOf(shared + "async fn a_saved_wait_keeps_billing_out_of_its_skipped_list");
  const end = source.indexOf("async fn reach_limit_at_prompt(", start);
  if (start < 0 || end < 0) throw new Error("Missing the storage-specific case");
  const baseline = source.slice(0, start) + source.slice(end);
  writeFileSync(caseFile, baseline);
  const line = baseline.split("\n").findIndex((text) => text.trim() === "told[0].1.contains(reason),");
  if (line < 1) throw new Error("Missing the letter assertion");
  for (const name of paused) {
    const { status, out } = test(["--lib"], `${module}::${name}`);
    if (
      status === 0 ||
      !out.includes("test result: FAILED. 0 passed; 1 failed; 0 ignored;") ||
      !out.includes(`${caseFile}:${line}:`) ||
      !out.includes("Its limit is used up and no other account has room.")
    ) {
      console.error(`The baseline did not fail at the paused project's letter assertion for ${name}`);
      failure = true;
    }
  }
} else {
  requirePass(["--lib"], `${module}::`, 11, false);
  requirePass(
    ["--lib"],
    "ipc::control::tests::stop_reasons::a_stop_letter_uses_the_generic_billing_reason_of_an_old_block",
    1,
  );
  if (process.platform === "win32") {
    console.log("The protected fixture returns early on Windows. The library case checks the stored list there.");
  }
  requirePass(
    ["--test", "claude_adapter"],
    "role_tabs::move_by_hand::automatic_move_records_every_skipped_claude_target_in_order",
    1,
  );
}
process.exitCode = failure ? 1 : 0;
