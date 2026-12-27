import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

if (!process.env.CI) throw new Error("Run this probe on GitHub Actions");

const libraryCases = [
  "an_agent_starts_on_antigravity_only_after_the_person_was_asked",
  "a_consent_to_extra_charges_ends_no_question_of_an_unnamed_start_on_antigravity",
  "a_consent_given_while_the_request_waits_leaves_its_yes_good",
  "a_consent_ends_no_question_in_a_project_that_never_chose_its_accounts",
  "an_unverified_billing_route_is_never_picked",
  "a_cold_antigravity_plan_reads_models_before_choosing_how_to_start",
  "a_reboot_does_not_start_an_antigravity_account_with_an_open_charge_answer",
  "a_pristine_antigravity_resume_checks_credits_again",
  "a_queued_antigravity_dispatch_checks_credits_again",
  "a_silent_antigravity_dispatch_tells_its_dispatcher_after_ten_checks",
  "idle_dispatch_asks_for_a_stored_key_before_stopping",
  "idle_dispatch_asks_for_unknown_overage_before_stopping",
  "the_next_queued_task_launches_after_a_refusal_without_a_reason",
  "an_account_the_person_chose_for_the_role_is_not_asked_about",
  "an_agent_goes_on_with_a_session_unasked_and_asks_for_a_new_one",
  "an_agent_that_has_said_nothing_since_its_return_goes_on_unasked",
  "a_proved_antigravity_subscription_starts_from_the_plan",
  "an_antigravity_key_cannot_pay_as_a_subscription",
  "antigravity_below_1_5_32_cannot_prove_subscription_billing",
  "antigravity_with_unknown_version_cannot_prove_subscription_billing",
  "antigravity_with_credits_on_does_not_start_automatically",
  "antigravity_with_unreadable_settings_does_not_start_automatically",
  "antigravity_with_google_cloud_does_not_start_automatically",
  "antigravity_does_not_take_a_stored_reading_when_this_start_gets_no_reply",
  "an_antigravity_reply_cannot_prove_another_account",
  "an_antigravity_reply_cannot_prove_another_executable",
  "an_antigravity_reply_cannot_prove_another_environment",
  "reboot_recovers_antigravity_when_the_subscription_is_proved",
  "recovery_retries_after_antigravity_does_not_confirm_the_subscription",
  "a_plan_tries_claude_after_antigravity_gives_no_proof",
  "an_antigravity_move_checks_the_cold_program_and_waits_if_it_is_silent",
  "a_move_to_antigravity_with_credits_on_reports_a_metered_target",
  "antigravity_recovery_leaves_the_project_free_while_asking_for_quota",
  "an_account_whose_client_never_says_who_pays_starts_as_before_where_an_agent_names_it",
  "a_silent_named_antigravity_account_asks_the_person_before_starting",
  "the_person_can_approve_the_same_silent_named_antigravity_account",
  "a_named_antigravity_account_with_adc_asks_with_the_google_cloud_warning",
  "antigravity_path_alias_finds_the_observed_version",
  "the_limit_tab_waits_for_proof_from_its_only_antigravity_successor",
  "an_antigravity_limit_tab_does_not_promise_a_restart_before_proof",
  "reopening_the_window_brings_back_antigravity_on_a_key",
  "reopening_the_window_brings_back_antigravity_without_a_quota_reply",
  "an_unused_antigravity_window_needs_no_reset_time",
  "a_used_antigravity_window_needs_a_reset_time",
  "an_antigravity_window_with_a_past_reset_does_not_prove_the_subscription",
  "a_new_session_that_adehq_opens_after_a_restart_asks_nobody",
  "a_recovery_on_antigravity_asks_nobody",
  "a_limit_tab_says_that_antigravity_needs_a_manual_restart",
];
const registryCases = [
  "antigravity_registration_fills_sign_in_and_limits_from_one_recorded_run",
  "antigravity_credits_setting_keeps_the_overage_possible_until_it_is_off",
];

let failed = false;
function cargo(target, args) {
  const result = spawnSync(
    "cargo",
    [
      "test",
      "--locked",
      "-p",
      "ade-core",
      "--features",
      "test-loopback,sandbox",
      ...target,
      "--",
      ...args,
    ],
    { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 },
  );
  if (result.error) throw result.error;
  const log = (result.stdout + result.stderr).replaceAll("\r\n", "\n");
  return { log, status: result.status };
}

const windows = process.platform === "win32";
const exactOnBoth = [
  "an_account_whose_client_never_says_who_pays_starts_as_before_where_an_agent_names_it",
  "an_antigravity_move_checks_the_cold_program_and_waits_if_it_is_silent",
];
const suites = windows
  ? [
      [["--test", "conformance"], registryCases],
      [["--lib"], libraryCases],
    ]
  : [[["--lib"], exactOnBoth]];
for (const [target, cases] of suites) {
  const listing = cargo(target, ["--list"]);
  if (listing.status !== 0) {
    console.error(listing.log);
    failed = true;
    continue;
  }
  const names = listing.log.split("\n");
  const selected = new Set();
  for (const name of cases) {
    const match = names.filter((line) => line.endsWith("::" + name + ": test"));
    if (match.length !== 1) {
      console.error("Expected exactly one test named " + name);
      failed = true;
      continue;
    }
    selected.add(match[0].slice(0, -": test".length));
  }
  for (const fullName of selected) {
    console.log("CASE " + fullName);
    const { log, status } = cargo(target, [fullName, "--exact", "--nocapture"]);
    console.log(log);
    if (status !== 0 || !log.includes("1 passed; 0 failed;")) failed = true;
  }
}

if (windows) {
  for (const path of [
    "account_plan::failed_answers::",
    "account_plan::paid_sign_in::unpressed::",
  ]) {
    console.log("WHOLE " + path);
    const { log, status } = cargo(["--lib"], [path]);
    console.log(log);
    if (status !== 0 || /running 0 tests/.test(log)) failed = true;
  }
}

const lifecycle = "crates/ade-core/src/pty/lifecycle/";
const roles = lifecycle + "roles.rs";
const recovery = lifecycle + "roles/recovery.rs";
const tests = "crates/ade-core/src/ipc/control/tests/account_plan/";
const controls = [
  ...[
    "a_silent_named_antigravity_account_asks_the_person_before_starting",
    "the_person_can_approve_the_same_silent_named_antigravity_account",
    "a_named_antigravity_account_with_adc_asks_with_the_google_cloud_warning",
  ].map((test) => ({
    name: test + " without the named preflight",
    test,
    file: tests + "paid_sign_in/unpressed.rs",
    at: 'assert_eq!(asked["error"]["code"], "approval_required", "{asked}");',
    evidence: 'left: String("account_unusable")',
    changes: [
      [
        roles,
        "&& route::asked_by_an_agent(&receipt.request.principal)",
        "&& false",
      ],
    ],
  })),
  {
    name: "recovery reads quota with its project lock held",
    test: "antigravity_recovery_leaves_the_project_free_while_asking_for_quota",
    file: tests + "failed_answers.rs",
    at: 'assert!(free, "the project was locked while Antigravity answered");',
    evidence: "the project was locked while Antigravity answered",
    changes: [
      [
        recovery,
        "let agy = (told.is_ok() && account.account.client == AccountClient::Antigravity)\n" +
          "                    .then(|| read_antigravity_for_recovery(service, account));",
        "let agy = None;",
      ],
      [
        recovery,
        "let proof = heard.route.as_ref().and_then(|answer| answer.agy.as_ref());",
        "let delayed = read_antigravity_for_recovery(service, &account);\n" +
          "            let proof = heard.route.as_ref().and_then(|answer| answer.agy.as_ref()).or(Some(&delayed));",
      ],
    ],
  },
];

for (const control of controls) {
  const originals = new Map();
  try {
    const lines = readFileSync(control.file, "utf8").split("\n");
    const matches = lines.flatMap((line, i) =>
      line.includes(control.at) ? [i + 1] : [],
    );
    if (matches.length !== 1)
      throw new Error("Missing assertion for " + control.name);
    // A multi-line assert can report the opening assert_eq!, before an argument on the next line.
    let line = matches[0];
    while (line > 0 && !lines[line - 1].includes("assert")) line--;
    if (line === 0) throw new Error("Missing assertion for " + control.name);
    for (const [file, before, after] of control.changes) {
      const source = readFileSync(file, "utf8");
      if (!originals.has(file)) originals.set(file, source);
      if (source.split(before).length !== 2) {
        throw new Error(
          "Expected one match in " + file + " for " + control.name,
        );
      }
      writeFileSync(file, source.replace(before, after));
    }
    console.log("CONTROL " + control.name + " AT " + control.file + ":" + line);
    const result = cargo(["--lib"], [control.test, "--nocapture"]);
    console.log(result.log);
    const file = control.file.replace("crates/ade-core/", "");
    if (
      result.status === 0 ||
      !result.log.includes("running 1 test") ||
      !result.log.includes("0 passed; 1 failed;") ||
      !result.log.replaceAll("\\", "/").includes(file + ":" + line + ":") ||
      !result.log.includes(control.evidence)
    ) {
      console.error(
        "Control did not fail at its expected assertion: " + control.name,
      );
      failed = true;
    }
  } catch (error) {
    console.error(error);
    failed = true;
  } finally {
    for (const [file, source] of originals) writeFileSync(file, source);
  }
}
if (failed) process.exitCode = 1;
