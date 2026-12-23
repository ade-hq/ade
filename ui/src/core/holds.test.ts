import { expect, test } from "vitest";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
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
