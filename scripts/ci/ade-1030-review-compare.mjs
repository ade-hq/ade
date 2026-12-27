import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const core = "crates/ade-core/src";
const ended = `${core}/tasks/ended.rs`;
const moves = `${core}/pty/lifecycle/moves.rs`;
const casePath = "ipc/control/tests/account_plan/standing/stopped_work/refusal_letters";
const cases = casePath.replaceAll("/", "::") + "::";
const caseFile = `${core}/${casePath}.rs`;
const hold = "ADE_1030_DISABLED_CHECK";
const disabled = (check) => `(cfg!(test) && std::env::var("${hold}").as_deref() == Ok("${check}"))`;
const args = ["test", "--locked", "-p", "ade-core", "--features", "sandbox", "--lib"];

function change(path, from, to) {
  const source = readFileSync(path, "utf8");
  if (source.split(from).length !== 2) throw new Error(`Expected one anchor in ${path}: ${from}`);
  writeFileSync(path, source.replace(from, to));
}

if (process.argv[2] === "instrument") {
  change(
    ended,
    "    if let Some(reasons) = reasons {",
    `    if ${disabled("fresh-empty")} && skipped.is_some_and(|skips| skips.is_empty()) {
        return Ok(None);
    }
    if let Some(reasons) = reasons {`,
  );
  change(
    ended,
    "        let kept = if after_press {",
    `        let kept = if after_press && !${disabled("kept-reason")} {`,
  );
  change(
    ended,
    "    if after_press\n        && ended.reason",
    `    if after_press\n        && !${disabled("duplicate-letter")}\n        && ended.reason`,
  );
  change(
    moves,
    "else if trust_pending.contains(id) {",
    `else if trust_pending.contains(id) && !${disabled("hooks")} {`,
  );
  change(
    moves,
    "let billing = (error.code == ErrorCode::MeteredTarget)",
    `let billing = (error.code == ErrorCode::MeteredTarget && !${disabled("billing")})`,
  );
  process.exit(0);
}

let failed = false;
const build = spawnSync("cargo", [...args, "--no-run"], { stdio: "inherit" });
if (build.status !== 0) throw new Error(String(build.error ?? "The probe build failed"));

function test(selector, mutation) {
  const env = { ...process.env };
  delete env[hold];
  if (mutation) env[hold] = mutation;
  console.log(`\n${mutation ?? "candidate"}: ${selector}`);
  const run = spawnSync(
    "cargo",
    [...args, selector, "--", ...(mutation ? ["--exact", "--nocapture"] : ["--test-threads=4"])],
    { env, encoding: "utf8", maxBuffer: 24 * 1024 * 1024 },
  );
  const out = (run.stdout ?? "").replaceAll("\r", "");
  const err = (run.stderr ?? "").replaceAll("\r", "");
  process.stdout.write(out);
  process.stderr.write(err);
  if (run.error || run.signal) throw new Error(String(run.error ?? run.signal));
  return { status: run.status, out: out + "\n" + err };
}

for (const selector of [
  "ipc::control::tests::account_plan::standing::stopped_work::",
  "ipc::control::tests::stop_reasons::",
  "ipc::control::tests::account_plan::standing::limit_move::",
  "tasks::",
]) {
  const { status, out } = test(selector);
  const announced = out.match(/^running ([1-9]\d*) tests?$/m)?.[1];
  const passed = out.match(/^test result: ok\. (\d+) passed; 0 failed; 0 ignored;/m)?.[1];
  if (status !== 0 || !announced || announced !== passed) {
    console.error(`Incomplete candidate suite: ${selector}`);
    failed = true;
  } else {
    console.log(`All ${passed} candidate cases passed in ${selector}`);
  }
}

const controls = [
  ["fresh-empty", "a_stop_letter_at_turn_end_knows_the_project_has_only_one_account", "expected"],
  ["fresh-empty", "a_stop_letter_at_the_prompt_knows_the_project_has_only_one_account", "expected"],
  ["fresh-empty", "a_stop_letter_at_the_prompt_does_not_count_another_projects_account", "expected"],
  ["hooks", "a_codex_stop_letter_names_the_spares_unapproved_hooks", "expected"],
  ["billing", "a_legacy_prompt_stop_letter_names_the_key_on_its_spare", "expected"],
  ["billing", "a_legacy_prompt_stop_letter_names_possible_extra_charges", "expected"],
  ["billing", "a_legacy_prompt_stop_letter_names_unchecked_extra_charges", "expected"],
  ["kept-reason", "a_rolled_back_press_keeps_the_first_refusal_without_repeating_its_letter", "a rolled-back press changed the first refusal"],
  ["duplicate-letter", "a_rolled_back_press_keeps_the_first_refusal_without_repeating_its_letter", "a rolled-back press changed the first refusal"],
];
const source = readFileSync(caseFile, "utf8").split("\n");
for (const [mutation, name, message] of controls) {
  const anchor = mutation.endsWith("letter") || mutation === "kept-reason"
    ? 'work.told(&core),'
    : 'told[0].1.contains(reason),';
  const line = source.findIndex((one) => one.trim() === anchor);
  if (line < 1 || !source[line - 1].trim().startsWith("assert")) {
    throw new Error(`Missing assertion anchor: ${anchor}`);
  }
  const { status, out } = test(cases + name, mutation);
  const actual = out.match(/^\s*left: (.*)$/m)?.[1] ?? "";
  const expectedDetail = mutation === "kept-reason"
    ? actual.includes("The reason why no other account took it is not known.")
    : mutation === "duplicate-letter"
      ? actual.split("Extra charges beyond the subscription are possible here.").length === 3
      : true;
  if (
    status === 0 ||
    !out.includes("running 1 test") ||
    !out.includes("test result: FAILED. 0 passed; 1 failed; 0 ignored;") ||
    !out.replaceAll("\\", "/").includes(`${caseFile}:${line}:`) ||
    !out.includes(message) ||
    !expectedDetail
  ) {
    console.error(`Control did not fail at the intended assertion: ${mutation} / ${name}`);
    failed = true;
  } else {
    console.log(`Expected failure: ${mutation} / ${name} at ${caseFile}:${line}`);
  }
}
process.exitCode = failed ? 1 : 0;
