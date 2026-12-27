// The runner builds the candidate from the product tree, then compiles one
// instrumented test binary. Each child enables exactly one earlier behavior.
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

if (!process.env.CI || !process.env.ADE_1023_PRODUCT)
  throw new Error("This probe runs only in its hosted workflow");

const root = "crates/ade-core/src/";
const billing = root + "accounts/billing_route.rs";
const usage = root + "accounts/agy_usage.rs";
const refused = root + "ipc/control/tests/account_plan/failed_answers.rs";
const reboot = root + "ipc/control/tests/account_plan/unseen_payer.rs";
const windows = root + "accounts/billing_route/tests.rs";
const stop = root + "ipc/control/tests/account_plan/standing/stopped_work/";
const cases = [
  [
    "a_proved_antigravity_subscription_starts_from_the_plan",
    "old_picker",
    refused,
    "the proved subscription should start:",
  ],
  [
    "an_antigravity_key_cannot_pay_as_a_subscription",
    "key",
    refused,
    "Some(expected)",
  ],
  [
    "antigravity_below_1_5_32_cannot_prove_subscription_billing",
    "old_version",
    refused,
    "Some(expected)",
  ],
  [
    "antigravity_with_unknown_version_cannot_prove_subscription_billing",
    "unknown_version",
    refused,
    "Some(expected)",
  ],
  [
    "antigravity_with_credits_on_does_not_start_automatically",
    "credits",
    refused,
    "Some(expected)",
  ],
  [
    "antigravity_with_unreadable_settings_does_not_start_automatically",
    "settings",
    refused,
    "Some(expected)",
  ],
  [
    "antigravity_with_google_cloud_does_not_start_automatically",
    "adc",
    refused,
    "Some(expected)",
  ],
  [
    "antigravity_does_not_take_a_stored_reading_when_this_start_gets_no_reply",
    "stored",
    refused,
    "Some(expected)",
  ],
  [
    "an_antigravity_reply_cannot_prove_another_account",
    "account",
    usage,
    "a reply from another attempt",
  ],
  [
    "an_antigravity_reply_cannot_prove_another_executable",
    "program",
    usage,
    "a reply from another attempt",
  ],
  [
    "an_antigravity_reply_cannot_prove_another_environment",
    "environment",
    usage,
    "a reply from another attempt",
  ],
  [
    "reboot_recovers_antigravity_when_the_subscription_is_proved",
    "old_recovery",
    reboot,
    "the proved subscription should resume",
  ],
  [
    "recovery_retries_after_antigravity_does_not_confirm_the_subscription",
    "sleep_through_sign_in",
    reboot,
    "the successful sign-in check should wake",
  ],
  [
    "the_limit_tab_waits_for_proof_from_its_only_antigravity_successor",
    "old_successor",
    stop + "no_account.rs",
    "the successor still needs proof:",
  ],
  [
    "an_antigravity_limit_tab_does_not_promise_a_restart_before_proof",
    "old_answer",
    stop + "own_stops/command/antigravity.rs",
    "waiting for subscription proof:",
  ],
  [
    "reopening_the_window_brings_back_antigravity_on_a_key",
    "restore_needs_proof",
    reboot,
    "reopening the window must bring the agent back",
  ],
  [
    "reopening_the_window_brings_back_antigravity_without_a_quota_reply",
    "restore_needs_proof",
    reboot,
    "reopening the window must bring the agent back",
  ],
  [
    "an_unused_antigravity_window_needs_no_reset_time",
    "old_reset",
    windows,
    "AGY_QUOTA_AT), Ok(())",
  ],
  [
    "a_used_antigravity_window_needs_a_reset_time",
    "used_no_reset",
    windows,
    "AntigravityRefusal::SubscriptionUnverified",
  ],
  [
    "an_antigravity_window_with_a_past_reset_does_not_prove_the_subscription",
    "past_reset",
    windows,
    "AntigravityRefusal::SubscriptionUnverified",
  ],
  ["a_new_session_that_adehq_opens_after_a_restart_asks_nobody"],
  ["a_recovery_on_antigravity_asks_nobody"],
  ["a_limit_tab_says_that_antigravity_needs_a_manual_restart"],
];

function control(name) {
  return 'std::env::var("ADE_1023_CONTROL").as_deref() == Ok("' + name + '")';
}

function replace(file, old, replacement) {
  const text = readFileSync(file, "utf8");
  if (!text.includes(old) || text.indexOf(old) !== text.lastIndexOf(old))
    throw new Error("Expected one mutation site in " + file + ": " + old);
  writeFileSync(file, text.replace(old, replacement));
}

function mutate() {
  const moves = root + "accounts/moves.rs";
  replace(
    moves,
    "return super::billing_route::antigravity_settings(self, row)",
    "if " +
      control("old_picker") +
      " { return Err(NoPlan::Unproven); }\n" +
      "            return super::billing_route::antigravity_settings(self, row)",
  );
  replace(
    billing,
    "if row.account.has_no_plan() {",
    "if row.account.has_no_plan() && !(" + control("key") + ") {",
  );
  replace(
    billing,
    "detection::version(platform, &env, program.as_path(), timeout).ok_or(Version)?;",
    "detection::version(platform, &env, program.as_path(), timeout)\n" +
      "                    .or_else(|| (" +
      control("unknown_version") +
      ').then(|| "1.5.32".into()))\n' +
      "                    .ok_or(Version)?;",
  );
  replace(
    billing,
    "if !antigravity::supported(Some(version.trim_start_matches('v'))) {",
    "if !antigravity::supported(Some(version.trim_start_matches('v'))) && !(" +
      control("old_version") +
      ") {",
  );
  replace(
    billing,
    "if agy_usage::credits_at(row.canonical.as_path()).map_err(|_| Settings)? {",
    "let credits = agy_usage::credits_at(row.canonical.as_path());\n" +
      "    let credits = if " +
      control("settings") +
      " { credits.unwrap_or(false) }\n" +
      "        else { credits.map_err(|_| Settings)? };\n" +
      "    if credits && !(" +
      control("credits") +
      ") {",
  );
  replace(
    billing,
    "if antigravity::adc_enabled(service.platform.paths.home()).map_err(|_| Settings)? {",
    "if antigravity::adc_enabled(service.platform.paths.home()).map_err(|_| Settings)?\n" +
      "        && !(" +
      control("adc") +
      ") {",
  );
  replace(
    billing,
    "agy_usage::read_usage(platform, env, program.as_path().to_owned(), until)",
    "agy_usage::read_usage(platform, env, program.as_path().to_owned(), until)\n" +
      "                    .or_else(|| if " +
      control("stored") +
      " {\n" +
      "                        row.account.limits.as_ref().map(|reading| Answer::Windows(reading.windows.clone()))\n" +
      "                    } else { None })",
  );
  replace(
    usage,
    "self.account == row.account.id\n            && self.home == row.canonical\n            && self.home_file == row.file_id",
    "((" +
      control("account") +
      ") || (self.account == row.account.id\n" +
      "            && self.home == row.canonical && self.home_file == row.file_id))",
  );
  replace(
    usage,
    "&& self.program == *program\n            && platform.paths.file_id(program.as_path()).ok().as_ref() == Some(&self.program_file)\n            && fs::metadata(program.as_path())\n                .is_ok_and(|revision| same_file_revision(&revision, &self.revision))",
    "&& ((" +
      control("program") +
      ") || (self.program == *program\n" +
      "            && platform.paths.file_id(program.as_path()).ok().as_ref() == Some(&self.program_file)\n" +
      "            && fs::metadata(program.as_path())\n" +
      "                .is_ok_and(|revision| same_file_revision(&revision, &self.revision))))",
  );
  replace(
    usage,
    "&& self.env.len() == env.len()\n            && self\n                .env\n                .iter()\n                .all(|(name, value)| env.get(name) == Some(value))",
    "&& ((" +
      control("environment") +
      ") || (self.env.len() == env.len()\n" +
      "            && self.env.iter().all(|(name, value)| env.get(name) == Some(value))))",
  );
  const recovery = root + "pty/lifecycle/roles/recovery.rs";
  replace(
    recovery,
    "match pin_antigravity_subscription(service, &account, &mut launch.plan, None) {",
    "if " +
      control("old_recovery") +
      " { return Ok(Attempt::GiveUp(RecoveryEndReason::BillingRoute)); }\n" +
      "            match pin_antigravity_subscription(service, &account, &mut launch.plan, None) {",
  );
  const duty = root + "supervisor/duty.rs";
  replace(
    duty,
    '    } else if matches!(\n        reason,\n        Some(\n            "limit"',
    "    } else if reason == Some(ANTIGRAVITY_PROOF) && (" +
      control("sleep_through_sign_in") +
      ') { return false; }\n    else if matches!(\n        reason,\n        Some(\n            "limit"',
  );
  replace(
    duty,
    "return crate::accounts::billing_route::antigravity_candidate(row).is_ok();",
    "return !(" +
      control("old_successor") +
      ") && crate::accounts::billing_route::antigravity_candidate(row).is_ok();",
  );
  replace(
    root + "tasks/ended/way_on.rs",
    "        // Recovery still needs fresh proof from the exact client it would launch.",
    "        if " +
      control("old_answer") +
      " { return Some(false); }\n" +
      "        // Recovery still needs fresh proof from the exact client it would launch.",
  );
  const restore = root + "pty/lifecycle/roles/window_close.rs";
  replace(
    restore,
    "        // Reusing the actual account need not change the role's saved preference.",
    "        if entry.client == AccountClient::Antigravity && (" +
      control("restore_needs_proof") +
      ") {\n" +
      "            if let Some(id) = entry.account_id.as_deref() {\n" +
      '                let record = store.lock().expect("store poisoned").account(id).map_err(store_failure)?;\n' +
      "                if let Some(record) = record {\n" +
      "                    crate::accounts::billing_route::pin_antigravity_subscription(service, &record, &mut launch.plan, None)\n" +
      "                        .map_err(|cause| cause.error(id))?;\n" +
      "                }\n" +
      "            }\n" +
      "        }\n" +
      "        // Reusing the actual account need not change the role's saved preference.",
  );
  replace(
    billing,
    "parse_limit_timestamp(reset).is_some_and(|reset| reset > at)",
    "parse_limit_timestamp(reset).is_some_and(|reset| reset > at || (" +
      control("past_reset") +
      "))",
  );
  replace(
    billing,
    "None => used == 0.0 && !window.reached,",
    "None => !(" +
      control("old_reset") +
      ") && (used == 0.0 && !window.reached || (" +
      control("used_no_reset") +
      ")),",
  );
}

function cargo(args, flag = "") {
  const output = spawnSync(
    "cargo",
    [
      "test",
      "--locked",
      "-p",
      "ade-core",
      "--features",
      "test-loopback,sandbox",
      "--lib",
      "--",
      ...args,
    ],
    {
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
      env: { ...process.env, ADE_1023_CONTROL: flag },
    },
  );
  if (output.error) throw output.error;
  const log = (output.stdout + output.stderr)
    .replaceAll("\\", "/")
    .replaceAll("\r\n", "\n");
  return { status: output.status, log };
}

function names() {
  const { status, log } = cargo(["--list"]);
  if (status !== 0) throw new Error(log);
  return log.split("\n").filter((line) => line.endsWith(": test"));
}

const candidate = names();
let failed = false;
function run(entry, controlCases = null) {
  const [name, flag, file, marker] = entry;
  const list = controlCases ?? candidate;
  const matching = list.filter((line) => line.endsWith("::" + name + ": test"));
  if (matching.length !== 1) {
    console.error("Expected exactly one Rust case: " + name);
    failed = true;
    return;
  }
  const fullName = matching[0].slice(0, -": test".length);
  console.log((controlCases ? "CONTROL " + flag : "PRODUCT") + " " + fullName);
  const { status, log } = cargo(
    [fullName, "--exact", "--nocapture"],
    controlCases ? flag : "",
  );
  console.log(log);
  if (!controlCases) {
    if (status !== 0 || !log.includes("1 passed; 0 failed;")) failed = true;
    return;
  }
  const source = readFileSync(file, "utf8").split("\n");
  const sites = [];
  let assertion = -1;
  for (const [index, line] of source.entries()) {
    if (line.includes("assert")) assertion = index + 1;
    if (line.includes(marker)) sites.push(assertion);
  }
  const inCase = sites.some((line) =>
    log.includes("panicked at " + file + ":" + line + ":"),
  );
  if (
    status === 0 ||
    !inCase ||
    !log.includes("0 passed; 1 failed;") ||
    !log.includes("thread '" + fullName + "'")
  ) {
    console.error(
      "Control did not reach its own assertion: " +
        fullName +
        " at " +
        file +
        ":" +
        sites.join(","),
    );
    failed = true;
  } else {
    console.log("Verified assertion control: " + name);
  }
}

for (const entry of cases) run(entry);
mutate();
const controls = names();
for (const entry of cases.filter(([, flag]) => flag)) run(entry, controls);
if (failed) process.exitCode = 1;
