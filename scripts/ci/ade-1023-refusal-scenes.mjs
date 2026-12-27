import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

if (!process.env.CI) throw new Error("Run this probe on GitHub Actions");

const cases = [
  "a_limit_move_leaves_out_antigravity_with_credits_on",
  "a_limit_recovery_waits_for_antigravity_and_starts_with_credits_off",
  "reboot_recovers_onto_claude_when_the_antigravity_account_is_now_metered",
  "a_queued_antigravity_dispatch_checks_credits_again",
  "a_silent_antigravity_dispatch_asks_the_person_and_tells_its_dispatcher",
  "a_queued_review_with_approved_strictness_still_asks_the_antigravity_payer",
  "a_saved_antigravity_account_needs_current_proof_for_a_start_and_a_new_session",
  "an_antigravity_request_discloses_google_cloud_and_cannot_reuse_the_yes_for_credits",
  "a_queued_antigravity_dispatch_reports_a_changed_source_before_credits",
  "a_cold_antigravity_relaunch_reads_models_and_pins_credits_off",
  "a_handover_with_credits_switched_on_keeps_the_outgoing_agent_running",
  "a_handover_keeps_the_proof_through_a_slow_stop_and_pack",
  "reboot_recovers_antigravity_when_the_subscription_is_proved",
  "recovery_retries_after_antigravity_does_not_confirm_the_subscription",
  "an_antigravity_move_checks_the_cold_program_and_waits_if_it_is_silent",
  "a_move_to_antigravity_with_credits_on_reports_a_metered_target",
  "a_saved_antigravity_account_starts_unasked_with_credits_pinned_off",
  "a_silent_antigravity_dispatch_by_the_person_ends_after_ten_checks",
  "a_pristine_antigravity_resume_checks_credits_again",
  "idle_dispatch_asks_for_a_stored_key_before_stopping",
  "idle_dispatch_asks_for_unknown_overage_before_stopping",
  "the_next_queued_task_launches_after_a_refusal_without_a_reason",
  "approving_a_promotion_does_not_approve_new_antigravity_charges",
  "a_named_antigravity_account_that_can_charge_starts_after_approval",
];
if (process.platform === "linux") {
  cases.push("the_preview_calls_no_opencode_session_missing");
}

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

const target = ["--lib"];
const listing = cargo(target, ["--list"]);
if (listing.status !== 0) throw new Error(listing.log);
const names = listing.log.split("\n");
function exact(name) {
  const matches = names.filter((line) => line.endsWith("::" + name + ": test"));
  if (matches.length !== 1)
    throw new Error("Expected exactly one test named " + name);
  return matches[0].slice(0, -": test".length);
}
for (const name of cases) {
  try {
    const fullName = exact(name);
    console.log("CASE " + fullName);
    const { log, status } = cargo(target, [fullName, "--exact", "--nocapture"]);
    console.log(log);
    if (status !== 0 || !log.includes("1 passed; 0 failed;")) failed = true;
  } catch (error) {
    console.error(error);
    failed = true;
  }
}

const lifecycle = "crates/ade-core/src/pty/lifecycle/";
const recovery = lifecycle + "roles/recovery.rs";
const tests = "crates/ade-core/src/ipc/control/tests/account_plan/";
const managed = lifecycle + "managed_plan.rs";
const route = lifecycle + "managed_plan/route.rs";
const handovers = lifecycle + "handovers.rs";
const roads = tests + "failed_answers/launch_roads.rs";
const caseSupport = "crates/ade-core/src/ipc/control/tests/account_plan.rs";
const controls = [
  {
    name: "silence is lost when the move choice omits its wait reason",
    test: "a_limit_recovery_waits_for_antigravity_and_starts_with_credits_off",
    file: roads,
    at: 'assert_eq!(waiting, "antigravity_subscription_unverified");',
    evidence: 'right: "antigravity_subscription_unverified"',
    changes: [
      [
        managed,
        ".find(|model| model.blocker == Some(crate::pty::ANTIGRAVITY_PROOF))",
        ".find(|_| false)",
      ],
    ],
  },
  {
    name: "credits on are not named when the move loses the metered refusal",
    test: "a_limit_move_leaves_out_antigravity_with_credits_on",
    file: roads,
    at: 'assert_eq!(metered, Some("metered"), "{skipped:?}");',
    evidence: 'right: Some("metered")',
    changes: [
      [managed, 'agy_blocker = Some("metered");', "agy_blocker = None;"],
    ],
  },
  {
    name: "handover proceeds without the proof before stopping the source",
    test: "a_handover_with_credits_switched_on_keeps_the_outgoing_agent_running",
    file: roads,
    at: 'assert!(terminal_generation(&core, &team.started["terminal"], 1).is_some());',
    evidence:
      'terminal_generation(&core, &team.started["terminal"], 1).is_some()',
    changes: [
      [
        handovers,
        "pick.pin(service, &account, &mut checked.plan)?;",
        "let _ = account;",
      ],
    ],
  },
  {
    name: "an own metered account cannot recover elsewhere without trying a successor",
    test: "reboot_recovers_onto_claude_when_the_antigravity_account_is_now_metered",
    file: caseSupport,
    at: '.expect("the selected Claude generation started")',
    evidence: "the selected Claude generation started: Timeout",
    changes: [
      [
        recovery,
        "Err(RouteFailure::GiveUp(reason)) => return replace(Attempt::GiveUp(reason)),",
        "Err(RouteFailure::GiveUp(reason)) => return Ok(Attempt::GiveUp(reason)),",
      ],
      [
        recovery,
        `return replace(refused);
            }
        } else if !super::super::moves::pin_plan_billing_route(`,
        `return Ok(refused);
            }
        } else if !super::super::moves::pin_plan_billing_route(`,
      ],
    ],
  },
  {
    name: "cold relaunch skips its model refresh",
    test: "a_cold_antigravity_relaunch_reads_models_and_pins_credits_off",
    file: roads,
    at: 'assert_eq!(vendor.models.load(Ordering::Acquire), 2, "{resumed}");',
    evidence: "left: 1",
    changes: [
      [
        route,
        "            pressed.refresh_antigravity(service, &cold);",
        "            let _ = cold;",
      ],
    ],
  },

  {
    name: "a queued billing refusal is replaced by changed",
    test: "a_queued_antigravity_dispatch_checks_credits_again",
    file: tests + "dispatch_wake.rs",
    at: 'assert_eq!(actual, Some(reason), "{dispatch:?}");',
    evidence: 'left: Some("changed")',
    prior: [
      lifecycle + "queued_dispatch.rs",
      lifecycle + "roles.rs",
      "crates/ade-core/src/pty/unread.rs",
    ],
    changes: [],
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
    while (line > 0 && !/assert|expect\(/.test(lines[line - 1])) line--;
    if (line === 0) throw new Error("Missing assertion for " + control.name);
    for (const file of control.prior ?? []) {
      originals.set(file, readFileSync(file, "utf8"));
      const beforeFix = execFileSync("git", ["show", "HEAD~3:" + file], {
        encoding: "utf8",
      });
      writeFileSync(file, beforeFix);
    }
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
    const result = cargo(target, [
      exact(control.test),
      "--exact",
      "--nocapture",
    ]);
    console.log(result.log);
    const file = control.file.replace("crates/ade-core/", "");
    if (
      result.status !== 101 ||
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
