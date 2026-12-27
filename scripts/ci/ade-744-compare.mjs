import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const core = "crates/ade-core/src";
const lifecycle = "pty/lifecycle";
const handover = `${lifecycle}/limit_handover.rs`;
const standing = "pty/standing.rs";
const tests =
  "ipc::control::tests::account_plan::standing::limit_move::cut_turn::";
const saved = new Map();
const edits = new Map();
const disabled = (check) =>
  `(std::env::var("ADE_744_DISABLED_CHECK").as_deref() == Ok("${check}"))`;

function change(file, before, after) {
  const path = `${core}/${file}`;
  const original = saved.get(path) ?? readFileSync(path, "utf8");
  saved.set(path, original);
  const source = edits.get(path) ?? original;
  if (source.split(before).length !== 2)
    throw new Error(`Comparison anchor in ${file} must occur once: ${before}`);
  edits.set(path, source.replace(before, after));
}

change(
  handover,
  "if target(account.account.client) {",
  `if target(account.account.client) && !${disabled("no-handover")} {`,
);
change(
  handover,
  "pub(super) const MIN_REMAINING_MS: i64 = 30 * 60 * 1_000;",
  `pub(super) fn min_remaining_ms() -> i64 {
    if ${disabled("short-reset")} { 0 } else { 30 * 60 * 1_000 }
  }`,
);
change(handover, ">= MIN_REMAINING_MS", ">= min_remaining_ms()");
change(
  `${lifecycle}/moves.rs`,
  ">= super::limit_handover::MIN_REMAINING_MS",
  ">= super::limit_handover::min_remaining_ms()",
);
change(
  `${lifecycle}/handovers.rs`,
  "self.check_successor(service, store, &args, (&project, id))?;",
  `if !${disabled("preflight")} {
    self.check_successor(service, store, &args, (&project, id))?;
  }`,
);
change(
  "wire/accounts.rs",
  "#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]\npub struct AccountHome {",
  `pub(crate) static ADE_744_APPROVAL_GIVEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountHome {`,
);
change(
  "wire/accounts.rs",
  "self.has_no_plan() || self.overage != AccountOverage::None",
  `self.has_no_plan() || (!${disabled("extra-charges")}
    && !(${disabled("approved-spend")} && ADE_744_APPROVAL_GIVEN.load(std::sync::atomic::Ordering::Acquire))
    && self.overage != AccountOverage::None)`,
);
change(
  "ipc/control/tests/account_plan/standing/limit_move/cut_turn.rs",
  'json!({"approval_id":approval,"decision":"approve"}),\n        )\n        .await);',
  `json!({"approval_id":approval,"decision":"approve"}),
        )
        .await);
    if ${disabled("approved-spend")} {
        crate::wire::accounts::ADE_744_APPROVAL_GIVEN.store(true, Ordering::Release);
    }`,
);
change(
  "accounts/billing_route.rs",
  "prepare_codex(&fs, home, cwd, env, codex)?;",
  `if !${disabled("codex-payer")} { prepare_codex(&fs, home, cwd, env, codex)?; }`,
);
change(
  "handover/preview.rs",
  "if self.cut_turn {",
  `if self.cut_turn && !${disabled("cut-note")} {`,
);
change(
  handover,
  "let restored = resume_source(service, store, record, cause);",
  `if ${disabled("rollback")} { return Ok(()); }
    let restored = resume_source(service, store, record, cause);`,
);
change(
  handover,
  "pub(crate) fn recover(service: &Arc<Service>, store: &SharedStore) -> Result<()> {",
  `pub(crate) fn recover(service: &Arc<Service>, store: &SharedStore) -> Result<()> {
    if ${disabled("crash-recovery")} { return Ok(()); }`,
);
change(
  handover,
  "    for row in db.all_handovers()? {",
  `    if ${disabled("window-close")} { return Ok(()); }
    for row in db.all_handovers()? {`,
);
change(
  "supervisor/mod.rs",
  "if stopping.window_close_pending()\n                && let Some(store)",
  `if !${disabled("skip-orderly-mark")}
                && (stopping.window_close_pending() || ${disabled("mark-all-stops")})
                && let Some(store)`,
);
change(
  "store/claude.rs",
  "&& !past.began_turn()\n                && let Some(carried) = &past.carried_limit",
  `&& !past.began_turn()
                && (!${disabled("carried-limit")} || past.carried().is_some())
                && let Some(carried) = &past.carried_limit`,
);
change(
  handover,
  "Ok(!row.request.cut_reset_attempted && reset_consent(db, row, generation)?)",
  `Ok(!${disabled("reset-disabled")} && !row.request.cut_reset_attempted && reset_consent(db, row, generation)?)`,
);
change(
  handover,
  "&& plan.plan.auto_move",
  `&& (plan.plan.auto_move || ${disabled("plan-consent")})`,
);
change(
  handover,
  "&& db.recovery_mark(&tab.id, generation)?.stop.is_none()",
  `&& (${disabled("owner-stop")} || db.recovery_mark(&tab.id, generation)?.stop.is_none())`,
);
change(
  handover,
  "&& db\n                .recovery_mark(&tab.id, generation)\n                .map_err(store_failure)?\n                .stop\n                .is_none()",
  `&& (${disabled("owner-stop")} || db.recovery_mark(&tab.id, generation).map_err(store_failure)?.stop.is_none())`,
);
change(
  handover,
  "|| db\n                .recovery_mark(&row.id, row.generation)\n                .map_err(store_failure)?\n                .stop\n                .is_some()",
  `|| (!${disabled("owner-stop")} && db.recovery_mark(&row.id, row.generation).map_err(store_failure)?.stop.is_some())`,
);
change(
  standing,
  "None => self\n                .payer_obstacle(service, store, role)?",
  `None if ${disabled("fresh-payer")} => None,
            None => self
                .payer_obstacle(service, store, role)?`,
);
change(
  "supervisor/mod.rs",
  'limit_fresh_ms: number("limit_fresh_ms", 300_000, 1, i64::MAX)?,',
  `limit_fresh_ms: if ${disabled("fresh-room")} { 24 * 60 * 60 * 1_000 } else { number("limit_fresh_ms", 300_000, 1, i64::MAX)? },`,
);
change(
  standing,
  "limit_handover::reset_failed(\n",
  `if !${disabled("failure-notice")} {
                    limit_handover::reset_failed(
`,
);
change(
  standing,
  "role.generation,\n                    )?;\n                    // Only a role",
  "role.generation,\n                    )?; }\n                    // Only a role",
);

const restartComparisons = [
  [
    "mark-all-stops",
    "an_orderly_restart_during_the_evidence_wait_restores_the_cut_turn_once",
    "the selected Claude generation started",
  ],
  [
    "mark-all-stops",
    "an_orderly_restart_preserves_the_restored_cut_reset_and_its_hint",
    "the selected Claude generation started",
  ],
  [
    "skip-orderly-mark",
    "an_orderly_shutdown_during_the_evidence_wait_keeps_the_role_stopped",
    "orderly close marked the cut turn before restart",
  ],
  [
    "skip-orderly-mark",
    "an_orderly_close_cancels_the_restored_cut_reset_even_after_room_returns",
    "orderly close marked the cut turn before restart",
  ],
];
const carryComparison = [
  "carried-limit",
  "a_core_crash_preserves_the_one_cut_turn_continuation",
  "the previous limit is carried on the restored session",
];
const carryOnly = process.argv.includes("--carry-only");
const restartOnly = process.argv.includes("--restart-only");
const comparisons = carryOnly
  ? [carryComparison]
  : restartOnly
    ? restartComparisons
    : [
        [
          "no-handover",
          "the_cut_turn_keeps_its_worktree_and_is_named_in_the_pack",
        ],
        [
          "short-reset",
          "a_reset_in_under_thirty_minutes_keeps_claude_at_its_limit",
        ],
        [
          "preflight",
          "codex_that_fails_its_preflight_leaves_the_cut_turn_in_claude",
        ],
        [
          "preflight",
          "input_during_the_cut_turn_preflight_cancels_the_handover",
        ],
        ["extra-charges", "extra_charges_are_not_assumed_free_for_a_cut_turn"],
        [
          "approved-spend",
          "a_persons_spend_approval_does_not_admit_the_automatic_handover",
        ],
        [
          "codex-payer",
          "a_key_or_unverified_codex_payer_cannot_take_a_cut_turn",
        ],
        [
          "cut-note",
          "the_cut_turn_keeps_its_worktree_and_is_named_in_the_pack",
        ],
        [
          "rollback",
          "a_quiet_successor_restores_the_original_session_without_another_attempt",
        ],
        [
          "rollback",
          "a_start_refused_after_the_stop_restores_the_original_session",
        ],
        [
          "crash-recovery",
          "startup_restores_a_cut_turn_whose_successor_never_proved_work",
        ],
        [
          "crash-recovery",
          "a_core_crash_preserves_the_one_cut_turn_continuation",
        ],
        [
          "window-close",
          "a_window_stop_left_on_disk_owns_the_cut_turn_after_a_crash",
        ],
        [
          "reset-disabled",
          "a_restored_cut_turn_goes_on_once_room_is_proved_after_its_reset",
        ],
        [
          "plan-consent",
          "switching_the_plan_off_holds_a_restored_cut_even_with_reset_recovery_on",
        ],
        ["owner-stop", "a_persons_stop_cancels_the_restored_cut_reset"],
        ["fresh-payer", "a_restored_cut_requires_a_new_subscription_answer"],
        ["fresh-room", "stale_room_does_not_continue_the_restored_cut"],
        [
          "failure-notice",
          "a_failed_cut_turn_continuation_tells_the_person_once",
        ],
        ...(process.argv.includes("--remaining")
          ? []
          : [carryComparison, ...restartComparisons]),
      ];

if (process.argv.includes("--check-anchors")) {
  console.log(
    `Prepared ${comparisons.length} comparisons in ${edits.size} files.`,
  );
} else {
  if (process.env.GITHUB_ACTIONS !== "true")
    throw new Error("These fixture runs belong on hosted CI.");
  const args = [
    "test",
    "--locked",
    "-p",
    "ade-core",
    "--features",
    "sandbox",
    "--lib",
  ];
  const run = (test, check, expected) => {
    const result = spawnSync(
      "cargo",
      [
        ...args,
        `${tests}${test}`,
        "--",
        "--test-threads=1",
        "--nocapture",
        ...(test ? ["--exact"] : []),
      ],
      {
        encoding: "utf8",
        maxBuffer: 16 * 1024 * 1024,
        env: { ...process.env, ADE_744_DISABLED_CHECK: check },
      },
    );
    if (result.error) throw result.error;
    const output = (result.stdout ?? "") + (result.stderr ?? "");
    const matched = check
      ? result.status === 101 &&
        output.includes(`test ${tests}${test}`) &&
        output.includes(`    ${tests}${test}`) &&
        output.includes("1 failed") &&
        (!expected || output.includes(expected))
      : result.status === 0 &&
        output.includes("test result: ok.") &&
        output.includes(`test ${tests}`);
    if (!matched) {
      console.error(output);
      throw new Error(
        `Unexpected ${check || "working"} result for ${test || "the fixture suite"}`,
      );
    }
    console.log(`${check || "working"}: ${test || "the fixture suite"}`);
    if (check) console.log(output);
  };

  const failed = [];
  const runNamed = (...args) => {
    try {
      run(...args);
    } catch (error) {
      failed.push(error);
    }
  };
  try {
    if (carryOnly || restartOnly) {
      for (const [, test] of comparisons) runNamed(test, "");
    } else {
      run("", "");
    }
    for (const [path, replacement] of edits) writeFileSync(path, replacement);
    for (const [check, test, expected] of comparisons)
      runNamed(test, check, expected);
    if (failed.length)
      throw new AggregateError(failed, "Fixture comparisons failed");
  } finally {
    for (const [path, original] of saved) writeFileSync(path, original);
  }
}
