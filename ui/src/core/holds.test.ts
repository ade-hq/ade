import { expect, test } from "vitest";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import { reasonText } from "./errors";
import { heldText } from "./holds";
import { blockedByHold, moveBlockedText, standingSkips } from "./moves";

const text = strings.core.held;
const early = "2026-12-24T10:00:00Z";
const late = "2026-12-25T10:00:00Z";

test("a refused start names the hold that alone keeps an account out", () => {
  const candidates = [
    { reasons: ["account_held", "vendor_limit_reached"], until: early },
    { reasons: ["account_held"], until: late },
    { reasons: ["vendor_limit_reached"] },
  ];
  expect(heldText("no_account", { candidates })).toBe(text.noneFree(late));
  expect(
    heldText("no_account", { candidates: candidates.slice(0, 1) }),
  ).toBeUndefined();
  expect(heldText("no_account", { client: "codex" })).toBeUndefined();
});

test("a named account and one held during the start have their own lines", () => {
  expect(
    heldText("account_unusable", { reason: "account_held", until: late }),
  ).toBe(text.account(late));
  expect(
    heldText("conflict", { reason: "pick_state_changed", until: late }),
  ).toBe(text.afterChoice(late));
  expect(
    heldText("conflict", { reason: "pick_state_changed" }),
  ).toBeUndefined();
  expect(
    heldText("account_unusable", { reason: "signed_out" }),
  ).toBeUndefined();
});

/** A stopped tab with two accounts skipped for their holds. */
function waiting(first?: string, second?: string): Common_Terminal {
  const skipped = [first, second].map((until, index) => ({
    account_id: `account-${String(index)}`,
    reason: "account_held",
    ...(until ? { until } : {}),
  }));
  return {
    title: "Worker",
    account_move_blocked: { skipped },
  } as unknown as Common_Terminal;
}

test("a stopped agent says until when, then that the first hold has ended", () => {
  const role = strings.terminal.role;
  const held = waiting(late, early);
  expect(blockedByHold(held)).toBe(early);
  expect(moveBlockedText(held)).toBe(role.moveHeld("Worker", early));
  expect(standingSkips(held)).toHaveLength(2);

  const ended = waiting(late);
  expect(blockedByHold(ended)).toBeUndefined();
  expect(moveBlockedText(ended)).toBe(role.moveHoldEnded("Worker"));
  expect(standingSkips(ended).map((skip) => skip.until)).toEqual([late]);
});

// ADE-620 (pick.md, "A start on a chosen client"): the refusal names the client that the person
// picked and never another one, with the time where the core knows it.
test("a refused start on a chosen client names that client", () => {
  const { chosenClient } = strings.core.launchAccount;
  const refused = (
    reason: string,
    candidates: object[],
    client = "claude_code",
  ) => reasonText("no_account", { client, reason, candidates, retry_at: late });
  const row = (reasons: string[], until?: string) => ({
    client: "claude_code",
    model: "claude-opus-5-5",
    reasons,
    ...(until ? { until } : {}),
  });
  const full = row(["vendor_limit_reached"]);
  const none = "no_eligible_option";
  expect(refused(none, [full])).toBe(chosenClient.noRoom("Claude Code", late));
  expect(refused(none, [full, row(["account_held"], early)])).toBe(
    chosenClient.held("Claude Code", early),
  );
  // An overloaded model is named itself, and its name says the client.
  expect(refused(none, [full, row(["capacity_block"], early)])).toBe(
    strings.core.overloaded.noneFree("Claude Opus 5.5", early),
  );
  expect(refused("no_account_in_plan", [row(["no_account_in_plan"])])).toBe(
    chosenClient.noAccount("Claude Code"),
  );
  expect(
    refused("client_not_in_table", [row(["client_not_in_table"])], "qwen_code"),
  ).toBe(chosenClient.noModel("Qwen Code"));
  // Nobody chose a client: the plan's own line (ADE-631). Without a plan there is none here.
  expect(reasonText("no_account", { reason: none, candidates: [full] })).toBe(
    strings.core.planRefused.limits(false),
  );
  expect(reasonText("no_account", { client: "codex" })).toBeUndefined();
});
