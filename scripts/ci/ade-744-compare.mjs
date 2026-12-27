import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const core = "crates/ade-core/src";
const lifecycle = "pty/lifecycle";
const handover = `${lifecycle}/limit_handover.rs`;
const fixture = "ipc/control/tests/account_plan/standing/limit_move/cut_turn.rs";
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

const gates = `${lifecycle}/gates.rs`;
change(
  gates,
  "(_, Some(row)) if row.request.to.account_id.as_deref() == Some(account) => {",
  `(_, Some(row)) if row.request.to.account_id.as_deref() == Some(account)
    && (!${disabled("discard-return-after-restart")} || row.from_generation + 1 == process.generation) => {`,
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
        if ${disabled("extra-charges")} || ${disabled("approved-spend")} {
            assert!(launches.try_recv().is_err(), "Codex started before a refusal: {reason}");
        }`,
);

change(
  `${lifecycle}/managed_plan/successor.rs`,
  ".observed_model\n            .as_deref()",
  `.observed_model
            .as_deref()
            .filter(|_| !${disabled("ignore-observed-model")})`,
);
change(
  gates,
  "if checked_return.cut_turn {\n                // The stop still belongs",
  `if checked_return.cut_turn && !${disabled("consume-before-preflight")} {
                // The stop still belongs`,
);
change(
  "pty/standing.rs",
  "cut.request.cut_reset_attempted = true;",
  `cut.request.cut_reset_attempted = !${disabled("save-attempt")};`,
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
  handover,
  "matches!(client, AccountClient::Codex | AccountClient::Antigravity)",
  `matches!(client, AccountClient::Codex | AccountClient::Antigravity)
        || (${disabled("qwen-considered")} && client == AccountClient::QwenCode)`,
);
change(
  "pty/standing.rs",
  "limit_handover::reset_failed(\n",
  `if !${disabled("failure-notice")} {
                    limit_handover::reset_failed(
`,
);
change(
  "pty/standing.rs",
  "role.generation,\n                    )?;\n                    // Only a role",
  "role.generation,\n                    )?; }\n                    // Only a role",
);

const observed = "a_refused_cut_turn_return_waits_for_its_observed_model";
const unexpectedLaunch = "assertion failed: core.launches.try_recv().is_err()";
const comparisons = [
  [
    "discard-return-after-restart",
    "a_refused_cut_turn_return_stays_due_through_a_core_restart",
    "waiting for the single return from the cut-turn handover",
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
  ["ignore-observed-model", observed, "the agent started another model while its own was paused"],
  ["consume-before-preflight", observed, "a refused return spent the one return"],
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
    "qwen-considered",
    "a_cut_turn_needs_a_proved_antigravity_payer_and_never_considers_qwen",
    "Qwen was considered for the cut turn",
  ],
  ["owner-stop", "a_persons_stop_cancels_the_restored_cut_reset", unexpectedLaunch],
  [
    "failure-notice",
    "a_failed_cut_turn_continuation_tells_the_person_once",
    "waiting for the failed continuation notice",
  ],
];

if (process.argv.includes("--check-anchors")) {
  console.log(`Prepared ${comparisons.length} comparisons in ${edits.size} files.`);
} else {
  if (process.env.GITHUB_ACTIONS !== "true")
    throw new Error("These fixture runs belong on hosted CI.");

  const failures = [];
  function run(check, suffix, expected) {
    const test = tests + suffix;
    console.log(`${check || "product"}: ${test}`);
    const args = [
      "test", "--locked", "-p", "ade-core", "--features", "sandbox", "--lib",
      test, "--", "--test-threads=1", "--nocapture", "--exact",
    ];
    const result = spawnSync("cargo", args, {
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
      env: {
        ...process.env,
        ADE_744_DISABLED_CHECK: check,
        ADE_744_TRACE_RESTART: "1",
      },
    });
    const output = (result.stdout ?? "") + (result.stderr ?? "");
    console.log(output);
    const matched = check
      ? result.status === 101 &&
        output.includes(`    ${test}`) &&
        output.includes("1 failed") &&
        output.includes(expected)
      : result.status === 0 && output.includes(`test ${test} ... ok`);
    if (result.error || !matched) {
      failures.push(result.error ?? new Error(`Unexpected ${check || "product"} result for ${test}`));
    }
  }

  try {
    for (const test of new Set(comparisons.map(([, test]) => test))) run("", test);
    for (const [path, replacement] of edits) writeFileSync(path, replacement);
    for (const [check, test, expected] of comparisons) run(check, test, expected);
    if (failures.length) throw new AggregateError(failures, "Fixture comparisons failed");
  } finally {
    for (const [path, original] of saved) writeFileSync(path, original);
  }
}
