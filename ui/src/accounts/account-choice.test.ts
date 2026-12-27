import { expect, test } from "vitest";
import type {
  Common_Account,
  Common_AccountPlan as Plan,
} from "../ipc/wire.generated";
import {
  changed,
  choiceOf,
  chosenIds,
  endedLimits,
  leaving,
  moved,
  planOf,
  rowOrder,
  samePlan,
  toggled,
  uncheckedCharges,
  withAll,
} from "./account-choice";

const account = (id: string, more: Partial<Common_Account> = {}) =>
  ({
    id,
    label: id,
    overage: "none",
    kind: "subscription",
    client: "claude_code",
    sign_in: { state: "signed_in", method: "claude.ai" },
    ...more,
  }) as Common_Account;
const one = account("one");
const two = account("two", { client: "codex" });
const three = account("three");
const key = account("key", { kind: "api_key" });
const accounts = [key, one, two, three];

const entry = (id: string, week: number | null = null) => ({
  account_id: id,
  client: accounts.find((each) => each.id === id)!.client,
  spend_cap: null,
  limit_share_percent: week,
  five_hour_share_percent: null,
});
const list = (...allowed: Plan["allowed"]): Plan => ({
  auto_move: true,
  allowed,
  overflow: [],
});
const all: Plan = {
  accounts: "all",
  auto_move: true,
  allowed: [],
  overflow: [],
};
const agent = (accountId: string, roleId = accountId) => ({
  id: roleId,
  roleId,
  accountId,
  name: roleId,
});
const nobody = () => false;

test("a saved list comes back as it was, spend cap and spare included", () => {
  const plan: Plan = {
    auto_move: false,
    allowed: [
      { ...entry("two", 30), five_hour_share_percent: 12 },
      {
        ...entry("one"),
        spend_cap: {
          usd: 5,
        } as unknown as Plan["allowed"][number]["spend_cap"],
      },
    ],
    overflow: [
      {
        account_id: "three",
        client: "claude_code",
        maximum: { window: "seven_day", max_percent: 80 },
      },
    ],
  };
  const choice = choiceOf(plan, accounts);
  expect(planOf(choice, accounts)).toEqual(plan);
  expect(choice.order).toEqual(["two", "one", "three", "key"]);
});

test("the accounts of now beside «all» are not a list, and are not sent back", () => {
  const choice = choiceOf(
    { ...all, allowed: [entry("two"), entry("one")] },
    accounts,
  );
  expect(planOf(choice, accounts)).toEqual(all);
  expect(choice.order.slice(0, 2)).toEqual(["two", "one"]);
  expect(samePlan(choice, choiceOf(all, accounts), accounts)).toBe(true);
});

test("a removed account is no row and is not sent again", () => {
  const choice = choiceOf(list(entry("one"), entry("two")), accounts);
  expect(planOf(choice, [one])).toEqual(list(entry("one")));
});

test("a tick moves no row, and one made again starts without its old limit", () => {
  const saved = choiceOf(list(entry("one", 30)), accounts);
  const ticked = toggled(saved, "three");
  expect(rowOrder(ticked.order, accounts)).toEqual(
    rowOrder(saved.order, accounts),
  );
  expect(chosenIds(ticked, accounts)).toEqual(["one", "three"]);
  const again = toggled(toggled(saved, "one"), "one");
  expect(again.chosen.one!.week).toBeNull();
  expect(toggled(saved, "two", 40).chosen.two!.week).toBe(40);
});

test("a moved account takes the place of the other in both directions", () => {
  const saved = choiceOf(
    list(entry("one"), entry("two"), entry("three")),
    accounts,
  );
  const ids = (choice: typeof saved) => chosenIds(choice, accounts);
  expect(ids(moved(saved, "three", "one"))).toEqual(["three", "one", "two"]);
  expect(ids(moved(saved, "one", "two"))).toEqual(["two", "one", "three"]);
  expect(moved(saved, "one", undefined)).toBe(saved);
});

test("a project without a plan shows the accounts of its old list first, in their order", () => {
  expect(choiceOf(null, accounts, ["key", "two"]).order).toEqual([
    "key",
    "two",
    "one",
    "three",
  ]);
});

test("the first list keeps its order and what stood on each account", () => {
  const start = choiceOf(null, accounts);
  const first = withAll(
    start,
    false,
    accounts,
    ["two", "one", "gone"],
    (id) => ({ week: id === "one" ? 40 : null }),
  );
  expect(planOf(first, accounts)).toEqual(list(entry("two"), entry("one", 40)));
  // A look at «all» and back keeps the ticks.
  const back = withAll(withAll(first, true, accounts, []), false, accounts, [
    "three",
  ]);
  expect(planOf(back, accounts)).toEqual(planOf(first, accounts));
});

test("what «all» ends is one limit only where every account has the same", () => {
  const ended = (...rows: Plan["allowed"]) =>
    endedLimits(choiceOf(list(...rows), accounts));
  expect(ended(entry("one"), entry("two"))).toBeNull();
  expect(ended(entry("one", 0), entry("two", 0))).toBe(0);
  expect(ended(entry("one", 40), entry("two"))).toBe("several");
  expect(ended({ ...entry("one", 40), five_hour_share_percent: 10 })).toBe(
    "several",
  );
});

test("an agent leaves an account that the choice held before, named or not", () => {
  const before = new Set(["one", "two"]);
  const choice = choiceOf(list(entry("one")), accounts);
  const now = [agent("one"), agent("two"), agent("key")];
  const named = (roleId: string) => roleId === "key" || roleId === "two";
  expect(leaving(choice, before, accounts, now, named)).toEqual({
    names: ["two"],
    accounts: ["two"],
    goOn: true,
    unstopped: [],
  });
  expect(leaving(choice, before, accounts, now, nobody).names).toEqual([
    "two",
    "key",
  ]);
});

test("an agent goes on only where adehq may start one by itself", () => {
  const goes = (left: Common_Account, autoMove = true) => {
    const connected = [left, two];
    const choice = {
      ...choiceOf(list(entry("one")), [one, two]),
      autoMove,
    };
    return leaving(
      choice,
      new Set(["one", "two"]),
      connected,
      [agent("two")],
      nobody,
    ).goOn;
  };
  expect(goes(one)).toBe(true);
  expect(goes(one, false)).toBe(false);
  expect(goes(account("one", { overage: "unknown" }))).toBe(false);
  expect(goes(account("one", { overage: "possible" }))).toBe(false);
  expect(
    goes(
      account("one", {
        sign_in: { state: "signed_out" } as Common_Account["sign_in"],
      }),
    ),
  ).toBe(false);
});

test("a program whose turns nobody sees end is named, not promised to stop", () => {
  const qwen = account("qwen", { client: "qwen_code" });
  const connected = [one, qwen];
  const left = leaving(
    choiceOf(list(entry("one")), connected),
    new Set(["one", "qwen"]),
    connected,
    [agent("qwen")],
    nobody,
  );
  expect(left.names).toEqual([]);
  expect(left.unstopped).toEqual(["qwen_code"]);
});

test("only accounts that adehq could pick count as unchecked", () => {
  expect(
    uncheckedCharges([
      one,
      account("open", { overage: "unknown" }),
      account("paid", { overage: "possible" }),
      account("qwen", { client: "qwen_code", overage: "unknown" }),
      key,
    ]),
  ).toEqual({ unchecked: 1, checked: 1, of: 2 });
});

test("a changed limit is kept on a chosen account only", () => {
  const choice = choiceOf(list(entry("one")), accounts);
  expect(changed(choice, "one", { week: 25 }).chosen.one!.week).toBe(25);
  expect(changed(choice, "two", { week: 25 })).toBe(choice);
});
