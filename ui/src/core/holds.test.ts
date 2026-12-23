import { expect, test } from "vitest";
import { strings } from "../strings";
import { heldText } from "./holds";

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
