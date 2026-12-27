import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const core = "crates/ade-core/src";
const lifecycle = "pty/lifecycle";
const handover = `${lifecycle}/limit_handover.rs`;
const standing = "pty/standing.rs";
const fixture =
  "ipc/control/tests/account_plan/standing/limit_move/cut_turn.rs";
const tests = fixture.slice(0, -3).replaceAll("/", "::") + "::";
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
  "if !args.source.stands() {\n            return Ok(());\n        }\n        let judged",
  `if !args.source.stands() || ${disabled("preflight")} {
            return Ok(());
        }
        let judged`,
);
change(
  `${lifecycle}/handovers.rs`,
  "&& super::moves::prompt_key(&source, process, now()) == Some(expected)\n                        && process.writer.check_handover_idle(expected.input, true)",
  `&& (${disabled("owner-input")}
                        || (super::moves::prompt_key(&source, process, now()) == Some(expected)
                            && process.writer.check_handover_idle(expected.input, true)))`,
);
// There are two charge checks. Leave payer determination, quota and account selection intact.
const chargeScope = `pub(crate) fn ade_744_allow_charges(&self) -> bool {
        self.client == crate::wire::agents::AccountClient::Codex
            && ADE_744_CHARGE_CANDIDATE.lock().unwrap().as_deref() == Some(self.id.as_str())
    }`;
change(
  "wire/accounts.rs",
  "        self.has_no_plan() || self.overage != AccountOverage::None\n    }",
  `        self.has_no_plan() || (!self.ade_744_allow_charges() && self.overage != AccountOverage::None)
    }

    ${chargeScope}`,
);
change(
  "wire/accounts.rs",
  "#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]\npub struct AccountHome {",
  `pub(crate) static ADE_744_CHARGE_CANDIDATE: std::sync::Mutex<Option<String>> =
    std::sync::Mutex::new(None);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountHome {`,
);
change(
  handover,
  "    if matches!(\n        account.account.client,",
  "    if !account.account.ade_744_allow_charges() && matches!(\n        account.account.client,",
);
change(
  fixture,
  'json!({"account_id":target.id,"overage":overage}),\n            )\n            .await);',
  `json!({"account_id":target.id,"overage":overage}),
            )
            .await);
        if ${disabled("extra-charges")} {
            *crate::wire::accounts::ADE_744_CHARGE_CANDIDATE.lock().unwrap() =
                Some(target.id.clone());
        }`,
);
change(
  fixture,
  'json!({"approval_id":approval,"decision":"approve"}),\n        )\n        .await);',
  `json!({"approval_id":approval,"decision":"approve"}),
        )
        .await);
    if ${disabled("approved-spend")} {
        *crate::wire::accounts::ADE_744_CHARGE_CANDIDATE.lock().unwrap() =
            Some(target.id.clone());
    }`,
);
change(
  fixture,
  'let skipped = wait("the reason why nothing moved", || {',
  `let skipped = wait("the reason why nothing moved", || {
        if ${disabled("short-reset")} || ${disabled("extra-charges")} || ${disabled("approved-spend")} {
            assert!(launches.try_recv().is_err(), "Codex started before a refusal: {reason}");
        }`,
);

change(
  fixture,
  'assert!(old_is_running, "Claude was stopped before the check");\n\n    tokio::time::sleep(LONG_ENOUGH).await;',
  `assert!(old_is_running, "Claude was stopped before the check");

    if ${disabled("owner-input")} {
        assert!(launches.recv_timeout(BOUND).is_err(), "Codex started despite owner input");
    }
    tokio::time::sleep(LONG_ENOUGH).await;`,
);
change(
  "handover/preview.rs",
  "if self.cut_turn {",
  `if self.cut_turn && !${disabled("cut-note")} {`,
);
change(
  "handover/mod.rs",
  'save(&mut files, "worktree.md", text, state)',
  `save(&mut files, "worktree.md", if ${disabled("worktree-note")} { String::new() } else { text }, state)`,
);
change(
  "pty/lifecycle.rs",
  "if !limit_handover::pending(&commit.row) {",
  `if !limit_handover::pending(&commit.row) || ${disabled("spawn-is-work")} {`,
);
change(
  handover,
  "let restored = resume_source(service, store, record, cause);",
  `if ${disabled("rollback")} { return Ok(()); }
    let restored = resume_source(service, store, record, cause);`,
);
change(
  handover,
  "let until = Instant::now() + FIRST_WORK;",
  `let operations = if ${disabled("locked-wait")} {
        let project = super::roles::role_project(store, &row.role_id)?;
        Some(service.pty.project_role_operations(&project))
    } else {
        None
    };
    let _probe_lock = operations.as_ref().map(|order| order.lock().unwrap());
    let until = Instant::now() + FIRST_WORK;`,
);
change(
  handover,
  "    service.notifications.cut_turn_stopped(\n",
  `    if ${disabled("stopped-notice")} { return Ok(()); }
    service.notifications.cut_turn_stopped(\n`,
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
  handover,
  "Ok(!row.request.cut_reset_attempted\n        && waiting_cut",
  `Ok(!${disabled("reset-disabled")} && !row.request.cut_reset_attempted\n        && waiting_cut`,
);
change(
  handover,
  "&& plan.plan.auto_move",
  `&& (plan.plan.auto_move || ${disabled("plan-consent")})`,
);
const respectStops = `(!${disabled("stop-successor")} && !${disabled("owner-stop")})`;
for (const terminal of ["tab", "row"]) {
  change(
    handover,
    `|| db\n                .recovery_mark(&${terminal}.id, ${terminal}.generation)\n                .map_err(store_failure)?\n                .stop\n                .is_some()`,
    `|| (${respectStops} && db.recovery_mark(&${terminal}.id, ${terminal}.generation).map_err(store_failure)?.stop.is_some())`,
  );
}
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

change(
  "accounts/moves.rs",
  "self.route_stands(row, cwd, env, whose, codex)?;",
  `self.route_stands(row, cwd, env, whose, codex)?;
        if row.account.client == AccountClient::Codex
            && (${disabled("key-is-payer")} || ${disabled("unknown-is-payer")})
        {
            return Ok(());
        }`,
);
change(
  fixture,
  'for payer in ["apiKey", ANOTHER_PROVIDER] {',
  `for payer in ["apiKey", ANOTHER_PROVIDER] {
        if (${disabled("key-is-payer")} && payer != "apiKey")
            || (${disabled("unknown-is-payer")} && payer != ANOTHER_PROVIDER)
        {
            continue;
        }`,
);
change(
  handover,
  "if let Some(row) = prior.as_ref().filter(|row| {",
  `if !${disabled("same-cut")} && let Some(row) = prior.as_ref().filter(|row| {`,
);
change(
  handover,
  "managed: Some(crate::pty::managed::writes_in_dialogue(&source)),",
  `managed: Some(!${disabled("original-mode")} && crate::pty::managed::writes_in_dialogue(&source)),`,
);
change(
  handover,
  "!past.began_turn()",
  `(${disabled("worked-before-restart")} || ${disabled("later-limit-policy")} || !past.began_turn())`,
);
change(
  "pty/standing.rs",
  "cut.request.cut_reset_attempted = true;",
  `cut.request.cut_reset_attempted = !${disabled("save-attempt")};`,
);
change(
  handover,
  "if !account.account.ade_744_allow_charges() && matches!(\n        account.account.client,",
  `if !account.account.ade_744_allow_charges()
        && !(${disabled("missing-codex-charge-answer")} && account.account.client == AccountClient::Codex)
        && !(${disabled("missing-claude-charge-answer")} && account.account.client == AccountClient::ClaudeCode)
        && matches!(\n        account.account.client,`,
);
change(
  fixture,
  "Some(blocks(core, role).pop()?.0)",
  `if ${disabled("missing-codex-charge-answer")} {
            assert!(launches.try_recv().is_err(), "Codex started without a confirmed charge answer");
        }
        Some(blocks(core, role).pop()?.0)`,
);
change(
  handover,
  "matches!(client, AccountClient::Codex | AccountClient::Antigravity)",
  `matches!(client, AccountClient::Codex | AccountClient::Antigravity)
        || (${disabled("qwen-considered")} && client == AccountClient::QwenCode)`,
);

const planning = `${lifecycle}/managed_plan/successor.rs`;
const gates = `${lifecycle}/gates.rs`;
change(
  planning,
  "if check.cut_turn {",
  `if check.cut_turn && !${disabled("return-to-another-account")} {`,
);
change(
  planning,
  ".observed_model\n            .as_deref()",
  `.observed_model\n            .as_deref()\n            .filter(|_| !${disabled("ignore-observed-model")})`,
);
change(
  "pick/evaluate.rs",
  "if !own && self.policy.owner.forbids(&option.model) {",
  `if !own && self.policy.owner.forbids(&option.model) && !${disabled("allow-fable-return")} {`,
);
change(
  gates,
  "if checked_return.cut_turn {\n                // The stop still belongs",
  `if checked_return.cut_turn && !${disabled("consume-before-preflight")} {
                // The stop still belongs`,
);
change(
  gates,
  "(_, Some(row)) if row.request.to.account_id.as_deref() == Some(account) => {",
  `(_, Some(row)) if row.request.to.account_id.as_deref() == Some(account)
    && (!${disabled("discard-return-after-restart")} || row.from_generation + 1 == process.generation) => {`,
);
change(
  "agents/waits.rs",
  ".filter(|block| {\n                !matches!(",
  `.filter(|block| {
                if ${disabled("ordinary-move-notice")} { return false; }
                if ${disabled("cut-turn-notice")} { return true; }
                !matches!(`,
);

change(
  "agents/waits.rs",
  "    if tab.binding.client == AccountClient::ClaudeCode\n        && wait",
  `    if !${disabled("planned-reset-limit-wait")}
        && tab.binding.client == AccountClient::ClaudeCode
        && wait`,
);
change(
  fixture,
  '(traced(&core, "account.return_refused") > 0 || !pending_failback(&core, &started))\n                    .then_some(true)',
  `if traced(&core, "account.return_refused") > 0 {
                    return Some(true);
                }
                if pending_failback(&core, &started) {
                    return None;
                }
                // A recorded return still has to publish its launch.
                let admitted: bool = core
                    .db()
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM role_handovers
                         WHERE role_id = ?1 AND from_generation = 2)",
                        [role.id.as_str()],
                        |row| row.get(0),
                    )
                    .unwrap();
                (!admitted).then_some(true)`,
);
change(
  fixture,
  "SELECT generations.ended_at IS NOT NULL, json_extract(request, '$.cut_reset_attempted')",
  "SELECT generations.ended_at IS NOT NULL, COALESCE(json_extract(request, '$.cut_reset_attempted'), 0)",
);
change(
  `${lifecycle}/moves.rs`,
  "                    super::limit_handover::candidates(&db, &plan)?",
  `                    let (other_clients, targets) = super::limit_handover::candidates(&db, &plan)?;
                    #[cfg(test)]
                    for id in &targets {
                        if db
                            .account(id)
                            .map_err(store_failure)?
                            .is_some_and(|row| row.account.client == AccountClient::QwenCode)
                        {
                            service.trace("account.cut_turn_qwen_considered");
                        }
                    }
                    (other_clients, targets)`,
);
change(
  fixture,
  'skipped.iter().all(|skip| skip["account_id"] != qwen.id),',
  `traced(&core, "account.cut_turn_qwen_considered") == 0
            && skipped.iter().all(|skip| skip["account_id"] != qwen.id),`,
);

const pack = "the_cut_turn_keeps_its_worktree_and_is_named_in_the_pack";
const quiet =
  "a_quiet_successor_restores_the_original_session_without_another_attempt";
const observed = "a_refused_cut_turn_return_waits_for_its_observed_model";
const missingClaude = "the selected Claude generation started";
const unexpectedLaunch = "assertion failed: core.launches.try_recv().is_err()";
const comparisons = [
  [
    "planned-reset-limit-wait",
    "a_failed_cut_turn_continuation_tells_the_person_once",
    "left: 2\n right: 1",
  ],
  ["return-to-another-account", pack, "waiting for the single return from the cut-turn handover"],
  ["allow-fable-return", pack, "claude-fable-5-2"],
  ["ignore-observed-model", observed, "the agent started another model while its own was paused"],
  ["consume-before-preflight", observed, "a refused return spent the one return"],
  ["discard-return-after-restart", "a_refused_cut_turn_return_stays_due_through_a_core_restart", "waiting for the single return from the cut-turn handover"],
  ["cut-turn-notice", "a_reset_in_under_thirty_minutes_keeps_claude_at_its_limit", "a refused cut turn notified the person"],
  ["ordinary-move-notice", "an_ordinary_move_block_with_the_same_skips_still_notifies_once", "waiting for the ordinary blocked move notice"],
  [
    "key-is-payer",
    "a_key_or_unverified_codex_payer_cannot_take_a_cut_turn",
    "Codex started without a verified subscription: apiKey",
  ],
  [
    "unknown-is-payer",
    "a_key_or_unverified_codex_payer_cannot_take_a_cut_turn",
    "Codex started without a verified subscription: another provider",
  ],
  ["same-cut", quiet, "a successor tried to take the same cut twice"],
  [
    "original-mode",
    "a_quiet_successor_restores_the_original_session_in_dialogue",
    "the restored Claude session must use dialogue",
  ],
  [
    "worked-before-restart",
    "a_restored_claude_that_worked_does_not_reopen_after_core_restart",
    unexpectedLaunch,
  ],
  [
    "later-limit-policy",
    "a_later_limit_on_restored_claude_uses_ordinary_reset_recovery",
    missingClaude,
  ],
  [
    "save-attempt",
    "a_crash_after_the_cut_reset_stop_does_not_retry_the_continuation",
    "right: (true, true)",
  ],
  [
    "stop-successor",
    "a_person_who_stops_the_provisional_successor_keeps_the_role_stopped",
    unexpectedLaunch,
  ],
  [
    "missing-codex-charge-answer",
    "a_cut_turn_requires_codex_to_confirm_that_it_has_no_credits",
    "Codex started without a confirmed charge answer",
  ],
  [
    "missing-claude-charge-answer",
    "a_restored_cut_requires_a_confirmed_charge_answer_after_reset",
    "Claude continued without a confirmed charge answer",
  ],
  [
    "qwen-considered",
    "a_cut_turn_needs_a_proved_antigravity_payer_and_never_considers_qwen",
    "Qwen was considered for the cut turn",
  ],
  ["no-handover", pack, "Codex must start after Claude's turn was cut"],
  ["cut-note", pack, 'brief.contains("The usage limit cut this turn short.")'],
  ["worktree-note", pack, '.contains("uncommitted.txt")'],
  ["spawn-is-work", pack, 'Some(("other_client", 1))'],
  [
    "short-reset",
    "a_reset_in_under_thirty_minutes_keeps_claude_at_its_limit",
    "Codex started before a refusal: reset_soon",
  ],
  [
    "preflight",
    "codex_that_fails_its_preflight_leaves_the_cut_turn_in_claude",
    "successor_did_not_start",
  ],
  [
    "owner-input",
    "input_during_the_cut_turn_preflight_cancels_the_handover",
    "Codex started despite owner input",
  ],
  [
    "extra-charges",
    "extra_charges_are_not_assumed_free_for_a_cut_turn",
    "Codex started before a refusal: metered",
  ],
  [
    "approved-spend",
    "a_persons_spend_approval_does_not_admit_the_automatic_handover",
    "Codex started before a refusal: metered",
  ],
  ["locked-wait", quiet, "the evidence wait locked the project"],
  ["rollback", quiet, missingClaude],
  [
    "rollback",
    "a_start_refused_after_the_stop_restores_the_original_session",
    missingClaude,
  ],
  [
    "crash-recovery",
    "startup_restores_a_cut_turn_whose_successor_never_proved_work",
    missingClaude,
  ],
  [
    "window-close",
    "a_window_stop_left_on_disk_owns_the_cut_turn_after_a_crash",
    [
      'right: ["window_close", "window_close"]',
      'InvalidColumnType(0, "stop_reason", Null)',
    ],
  ],
  [
    "stopped-notice",
    "a_failed_restore_tells_the_person_once_and_leaves_the_role_stopped",
    "waiting for the notice that Claude could not be restored",
  ],
  [
    "reset-disabled",
    "a_restored_cut_turn_goes_on_once_room_is_proved_after_its_reset",
    missingClaude,
  ],
  [
    "plan-consent",
    "switching_the_plan_off_holds_a_restored_cut_even_with_reset_recovery_on",
    unexpectedLaunch,
  ],
  [
    "owner-stop",
    "a_persons_stop_cancels_the_restored_cut_reset",
    unexpectedLaunch,
  ],
  [
    "fresh-payer",
    "a_restored_cut_requires_a_new_subscription_answer",
    "waiting for the fresh subscription check refused the restart",
  ],
  [
    "fresh-room",
    "stale_room_does_not_continue_the_restored_cut",
    unexpectedLaunch,
  ],
  [
    "failure-notice",
    "a_failed_cut_turn_continuation_tells_the_person_once",
    "waiting for the failed continuation notice",
  ],
].map(([check, test, expected]) => [check, `${tests}${test}`, expected]);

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
      [...args, test, "--", "--test-threads=1", "--nocapture", "--exact"],
      {
        encoding: "utf8",
        maxBuffer: 16 * 1024 * 1024,
        env: { ...process.env, ADE_744_DISABLED_CHECK: check },
      },
    );
    if (result.error) throw result.error;
    const output = ((result.stdout ?? "") + (result.stderr ?? "")).replaceAll("\r\n", "\n");
    const matched = check
      ? result.status === 101 &&
        output.includes(`test ${test}`) &&
        output.includes(`    ${test}`) &&
        output.includes("1 failed") &&
        [expected].flat().some((text) => output.includes(text))
      : result.status === 0 && output.includes(`test ${test} ... ok`);
    if (!matched) {
      console.error(output);
      throw new Error(`Unexpected ${check || "product"} result for ${test}`);
    }
    console.log(`${check || "product"}: ${test}`);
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
    for (const [suite, filter, threads] of [
      ["cut-turn", tests, 2],
      ["standing", "ipc::control::tests::account_plan::standing::", 4],
    ]) {
      console.log(`Product suite: ${suite}`);
      const result = spawnSync(
        "cargo",
        [...args, filter, "--", `--test-threads=${threads}`],
        { stdio: "inherit" },
      );
      if (result.status !== 0)
        failed.push(result.error ?? new Error(`Product suite failed: ${suite}`));
    }
    for (const [path, replacement] of edits) writeFileSync(path, replacement);
    for (const [check, test, expected] of comparisons) {
      if (check === "original-mode" && process.platform === "win32") {
        console.log("original-mode: Linux only, the Windows fixture exits before dialogue");
      } else {
        runNamed(test, check, expected);
      }
    }
    if (failed.length)
      throw new AggregateError(failed, "Fixture comparisons failed");
  } finally {
    for (const [path, original] of saved) writeFileSync(path, original);
  }
}
