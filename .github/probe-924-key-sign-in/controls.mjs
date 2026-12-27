import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import assert from "node:assert/strict";

const file = "crates/ade-core/src/pty/key_sign_in.rs";
const source = readFileSync(file, "utf8");
const cases = [
  {
    guard: '== Some("authentication_failed")',
    mutation: '== Some("other_error")',
    expected: [
      [
        "only_the_linked_claude_key_waits_after_the_authentication_failure",
        "the typed auth failure",
      ],
      [
        "a_refused_linked_key_stays_with_the_live_generation_on_window_reconnect",
        'right: Object {"account_id":',
      ],
    ],
  },
  {
    guard: "return still_refused(store, &refusal);",
    mutation: "return Ok(false);",
    expected: [
      [
        "stopping_the_generation_keeps_the_linked_key_refusal_in_the_tab",
        'right: Object {"account_id":',
      ],
      [
        "recovery_after_a_core_restart_waits_for_repair_of_the_refused_linked_key",
        'right: Object {"account_id":',
      ],
    ],
  },
  {
    guard: "key.check_requested_at.is_some_and(|at| at > refusal.at)",
    mutation: "key.check_requested_at.is_some_and(|at| at >= refusal.at)",
    expected: [
      [
        "only_a_replacement_or_a_check_asked_strictly_after_refusal_lifts_the_wait",
        "equal time leaves the wait in place",
      ],
    ],
  },
  {
    guard: "key.replaced_at.is_some_and(|at| at > refusal.at)",
    mutation: "key.replaced_at.is_some_and(|at| at == i64::MAX)",
    expected: [
      [
        "the_failed_turns_unacknowledged_letter_returns_once_after_key_replacement",
        "the failed turn's letter came back once",
      ],
    ],
  },
  {
    guard:
      ".is_some_and(|refusal| still_refused(store, refusal).unwrap_or(true))",
    mutation: ".is_some_and(|_| false)",
    expected: [
      [
        "the_letter_and_the_task_stay_queued_and_are_available_once_after_key_repair",
        'right: "key_sign_in"',
      ],
    ],
  },
  {
    guard: 'Some("PostToolUse")',
    mutation: 'Some("PostToolUseDisabled")',
    expected: [
      [
        "a_tool_answer_in_the_new_claude_turn_lifts_the_wait_before_stop",
        "waiting for the new turn's tool answer lifts the key wait",
      ],
    ],
  },
  {
    guard: ".is_some_and(|refusal| prompt == refusal.retry_prompt.as_deref())",
    mutation: ".is_some_and(|refusal| refusal.retry_prompt.is_some())",
    expected: [
      [
        "a_late_tool_answer_from_the_refused_claude_turn_does_not_lift_the_wait",
        "the tool report belongs to the refused turn",
      ],
    ],
  },
];

const namespace = "ipc::control::tests::account_plan::key_sign_in::";
try {
  for (const { guard, mutation, expected } of cases) {
    assert.equal(source.split(guard).length, 2, `expected one guard: ${guard}`);
    writeFileSync(file, source.replace(guard, mutation));
    for (const [name, marker] of expected) {
      const exact = namespace + name;
      const result = spawnSync(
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
          exact,
          "--exact",
          "--nocapture",
        ],
        { encoding: "utf8" },
      );
      const output = result.stdout + result.stderr;
      process.stdout.write(output);
      assert.equal(result.status, 101, name);
      assert(output.includes("running 1 test"), name);
      assert(output.includes(exact), name);
      assert(output.includes("test result: FAILED. 0 passed; 1 failed"), name);
      assert(output.includes(marker), `${name}: expected assertion ${marker}`);
      console.log(`Control reproduced the failure in ${name}`);
    }
  }
} finally {
  writeFileSync(file, source);
}
