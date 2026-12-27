import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const ended = "crates/ade-core/src/pty/lifecycle/moves.rs";
const casePath = "ipc/control/tests/account_plan/standing/stopped_work/refusal_letters";
const caseFile = "crates/ade-core/src/" + casePath + ".rs";
const selector =
  casePath.replaceAll("/", "::") + "::a_codex_stop_letter_names_the_spares_unapproved_hooks";
const switchName = "ADE_1030_DISABLE_HOOK_REASON";
const args = ["test", "--locked", "-p", "ade-core", "--features", "sandbox", "--lib"];

if (process.argv[2] === "instrument") {
  const source = readFileSync(ended, "utf8");
  const anchor = "else if trust_pending.contains(id) {";
  if (source.split(anchor).length !== 2) throw new Error("Expected one hook refusal branch");
  writeFileSync(
    ended,
    source.replace(
      anchor,
      'else if trust_pending.contains(id) && !(cfg!(test) && std::env::var_os("' +
        switchName +
        '").is_some()) {',
    ),
  );
  process.exit(0);
}

const build = spawnSync("cargo", [...args, "--no-run"], { stdio: "inherit" });
if (build.status !== 0) throw new Error(String(build.error ?? "The probe build failed"));

function run(control) {
  const env = { ...process.env };
  delete env[switchName];
  if (control) env[switchName] = "1";
  console.log(control ? "Control without the recorded hook reason" : "Candidate");
  const result = spawnSync("cargo", [...args, selector, "--", "--exact", "--nocapture"], {
    env,
    encoding: "utf8",
  });
  process.stdout.write(result.stdout ?? "");
  process.stderr.write(result.stderr ?? "");
  if (result.error || result.signal) throw new Error(String(result.error ?? result.signal));
  return {
    status: result.status,
    output: ((result.stdout ?? "") + "\n" + (result.stderr ?? "")).replaceAll("\r", ""),
  };
}

const candidate = run(false);
const control = run(true);
const line = readFileSync(caseFile, "utf8")
  .split("\n")
  .findIndex((text) => text.trim() === "told[0].1.contains(reason),");
if (line < 1) throw new Error("The letter assertion has moved");
const candidatePassed =
  candidate.status === 0 &&
  candidate.output.includes("running 1 test") &&
  candidate.output.includes("test result: ok. 1 passed; 0 failed; 0 ignored;");
const controlFailed =
  control.status !== 0 &&
  control.output.includes("running 1 test") &&
  control.output.includes("test result: FAILED. 0 passed; 1 failed; 0 ignored;") &&
  control.output.replaceAll("\\", "/").includes(caseFile + ":" + line + ":") &&
  control.output.includes("This account is unavailable for the move.");

if (!candidatePassed) console.error("The candidate did not pass the Codex hook letter case");
if (!controlFailed) console.error("The control did not fail at the Codex hook letter assertion");
if (candidatePassed && controlFailed) console.log("The Codex hook letter and its control passed");
process.exitCode = candidatePassed && controlFailed ? 0 : 1;
