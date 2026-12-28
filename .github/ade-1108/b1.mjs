import { execFileSync, spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const head = "fd5f69fd5fad83cbe0920abc76d9c8e9e6a2990c";
const root = "crates/ade-core/src";
const path = "ipc/control/tests/account_plan";
const prefix = path.replaceAll("/", "::");
const [phase, arm] = process.argv.slice(2);
const vendor = "extra_usage::vendor_cutoff::";
const wakes = "room_wakes::vendor_cutoff::";
const restore = "window_close::vendor_cutoff::";
const start =
  vendor +
  "a_plan_starts_beyond_its_reserve_when_claude_proves_extra_usage_off";
const possible =
  vendor +
  "a_persons_possible_keeps_the_reserve_when_claude_proves_extra_usage_off";
const oldYes =
  vendor +
  "an_old_full_limit_confirmation_does_not_start_a_vendor_stopped_claude_subscription";
const wake =
  wakes + "a_limit_stopped_agent_goes_on_when_proved_off_has_room_again";
const stopped =
  wakes + "proved_off_and_new_room_do_not_raise_the_agent_a_person_stopped";
const reopen =
  restore +
  "a_reopened_window_restores_proved_off_claude_at_ninety_nine_percent";
const carried =
  "dispatch_wake::stop_after_question::by_itself::said_off::a_word_that_nothing_is_charged_outlives_both_silences_of_the_question";
const consent =
  "unseen_payer::a_consent_to_extra_charges_ends_no_question_of_an_unnamed_start_on_antigravity";

const cases = [
  start,
  possible,
  vendor +
    "a_past_contradiction_needs_fresh_confirmed_claude_off_to_lift_the_reserve",
  vendor + "a_persons_old_no_is_not_vendor_proof_to_start_beyond_the_reserve",
  vendor + "a_plan_still_holds_at_the_vendor_stop_with_extra_usage_off",
  oldYes,
  wake,
  stopped,
  reopen,
  restore +
    "a_silent_claude_stop_keeps_the_future_reset_in_the_restore_summary",
  restore +
    "a_silent_undated_claude_stop_can_restore_with_fresh_vendor_off_proof",
];

const controls = {
  reserve: {
    file: "pick/room.rs",
    before:
      "        self.0.is_none() && purpose == Purpose::Start && proved_off",
    after: "        let _ = (self, purpose, proved_off);\n        false",
    checks: [
      [
        start,
        "extra_usage/vendor_cutoff.rs:104:",
        /verified off, vendor has room/,
      ],
      [wake, "account_plan.rs:300:", /the selected Claude generation started/],
      [
        stopped,
        "account_plan.rs:300:",
        /the selected Claude generation started/,
      ],
      [reopen, "window_close/vendor_cutoff.rs:23:", /right:.*continued/],
    ],
  },
  "old-consent": {
    file: "accounts/gate.rs",
    before:
      "        row.vendor_off(now()).is_none()\n            && (confirmation.confirm_extra_charge || !full_limit_may_charge(service, row))",
    after:
      "        (confirmation.confirm_extra_charge || !full_limit_may_charge(service, row))",
    checks: [[oldYes, "extra_usage/vendor_cutoff.rs:231:", /"ok"\s*:\s*true/]],
  },
  "carried-proof": {
    file: "accounts/gate.rs",
    before:
      "        Some(holds) => !holds,\n        None => may_cost_without_a_yes(service, row),",
    after:
      "        Some(false) => true,\n        Some(true) | None => may_cost_without_a_yes(service, row),",
    checks: [
      [
        carried,
        "dispatch_wake/stop_after_question/by_itself/said_off.rs:337:",
        /ADE1108 EndsAtOnce[\s\S]*left:.*limit_unknown[\s\S]*right:.*continued/,
      ],
    ],
  },
  "personal-possible": {
    file: "accounts/extra_usage.rs",
    before:
      "            || self.charges.person(account) == AccountOverage::Possible\n",
    after: "",
    checks: [
      [possible, "extra_usage/vendor_cutoff.rs:132:", /"ok"\s*:\s*true/],
    ],
  },
};

if (
  process.env.GITHUB_ACTIONS !== "true" ||
  !["compile", "run"].includes(phase)
) {
  throw new Error("Use compile or run in a fresh GitHub Actions checkout");
}
if (arm !== "candidate" && !Object.hasOwn(controls, arm)) {
  throw new Error("Unknown b1 arm");
}
const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
if (
  git("rev-parse", "HEAD") !== head ||
  git("status", "--porcelain", "--untracked-files=no")
) {
  throw new Error("Expected the pristine joined tree " + head);
}

const args = ["--locked", "-p", "ade-core", "--features", "sandbox"];
const control = controls[arm];
if (control) {
  const file = root + "/" + control.file;
  const source = readFileSync(file, "utf8");
  if (source.split(control.before).length !== 2) {
    throw new Error("Expected one switch in " + file);
  }
  writeFileSync(file, source.replace(control.before, control.after));
  if (git("diff", "--name-only") !== file) {
    throw new Error("Unexpected control diff");
  }
}

if (phase === "compile") {
  const status = spawnSync(
    "cargo",
    ["clippy", ...args, "--tests", "--", "-D", "warnings"],
    {
      stdio: "inherit",
    },
  );
  process.exit(status.status ?? 1);
}
if (process.platform === "win32" && control) {
  console.log("NOT RUN on Windows: " + arm);
  process.exit(0);
}

const scheduled = control
  ? control.checks
  : (process.platform === "win32" ? [consent] : [...cases, consent]).map(
      (name) => [name],
    );
if (process.platform === "win32") {
  console.log("NOT RUN on Windows: " + cases.length + " Claude meter cases");
}

let mismatches = 0;
for (const [name, location, clue] of scheduled) {
  const exact = prefix + "::" + name;
  const result = spawnSync(
    "cargo",
    ["test", ...args, "--lib", exact, "--", "--exact", "--nocapture"],
    {
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
      env: { ...process.env, CARGO_TERM_COLOR: "never" },
    },
  );
  const log = (result.stdout ?? "") + (result.stderr ?? "");
  console.log(log);
  const expectedLocation = location?.startsWith("account_plan.rs:")
    ? root + "/ipc/control/tests/" + location
    : root + "/" + path + "/" + location;
  const sourceLocation = expectedLocation.replaceAll("\\", "/");
  const normalizedLog = log.replaceAll("\\", "/");
  const observed =
    !result.error &&
    log.includes("running 1 test") &&
    (control
      ? result.status === 101 &&
        log.includes("test " + exact + " ... FAILED") &&
        normalizedLog.includes(sourceLocation) &&
        clue.test(log)
      : result.status === 0 && log.includes("test " + exact + " ... ok"));
  console.log(
    (observed ? (control ? "EXPECTED RED " : "PASS ") : "PROOF MISMATCH ") +
      exact,
  );
  if (!observed) mismatches += 1;
}
console.log(
  arm +
    ": " +
    (scheduled.length - mismatches) +
    "/" +
    scheduled.length +
    " outcomes matched",
);
process.exitCode = mismatches === 0 ? 0 : 1;
