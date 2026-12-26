import { expect, test } from "vitest";
import type { Common_Account } from "../ipc/wire.generated";
import {
  askedAccounts,
  changedAnswers,
  chargedAccounts,
  someFull,
} from "./extra-charges";

const account = (
  id: string,
  overage: Common_Account["overage"],
  more: Partial<Common_Account> = {},
) =>
  ({
    id,
    label: id,
    overage,
    kind: "subscription",
    client: "claude_code",
    sign_in: { state: "signed_in", method: "claude.ai" },
    ...more,
  }) as Common_Account;
const passed = (...ids: string[]) =>
  ids.map((account_id) => ({ account_id, reason: "metered" }));

test("only a subscription marked as able to charge is left to the person", () => {
  const paid = account("paid", "possible");
  const accounts = [
    paid,
    account("open", "unknown"),
    account("free", "none"),
    account("key", "possible", { kind: "api_key" }),
    account("other", "possible", { client: "codex" }),
    account("qwen", "possible", { client: "qwen_code" }),
    account("outside", "possible"),
  ];
  const all = passed("paid", "open", "free", "key", "other", "qwen");
  expect(chargedAccounts(all, "claude_code", accounts)).toEqual([paid]);
  // adehq reads no answer about extra charges for this program.
  expect(chargedAccounts(all, "qwen_code", accounts)).toEqual([]);
  // Passed over for its limit, it only waits.
  expect(
    chargedAccounts(
      [{ account_id: "paid", reason: "vendor_limit_reached" }],
      "claude_code",
      accounts,
    ),
  ).toEqual([]);
});

test("a limit beside an account that can charge is said too", () => {
  expect(someFull(passed("paid"))).toBe(false);
  expect(
    someFull([
      ...passed("paid"),
      { account_id: "full", reason: "vendor_limit_reached" },
    ]),
  ).toBe(true);
});

test("the check asks about subscriptions only and saves what the person changed", () => {
  const accounts = [
    account("a", "unknown"),
    account("b", "possible"),
    account("key", "unknown", { kind: "api_key" }),
    account("by-key", "unknown", {
      sign_in: { state: "signed_in", method: "api_key" },
    } as Partial<Common_Account>),
  ];
  expect(askedAccounts(accounts).map(({ id }) => id)).toEqual(["a", "b"]);
  expect(
    changedAnswers({ a: "none", b: "possible", gone: "none" }, accounts),
  ).toEqual([{ account_id: "a", overage: "none" }]);
});
