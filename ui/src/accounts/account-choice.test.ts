import { expect, test } from "vitest";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import type {
  Common_Account,
  Common_AccountPlanAutomaticAccount as AutomaticAccount,
  Common_AccountPlan as Plan,
} from "../ipc/wire.generated";
import {
  changed,
  chargesLine,
  choiceOf,
  chosenIds,
  endedLimits,
  leaving,
  moved,
  outsideBefore,
  pickable,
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
    home: { state: "ok" },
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
  const to = (id: string, target?: string, connected = accounts) =>
    moved(saved, id, target, connected);
  expect(ids(to("three", "one"))).toEqual(["three", "one", "two"]);
  expect(ids(to("one", "two"))).toEqual(["two", "one", "three"]);
  expect(to("one")).toBe(saved);
  // One connected while the choice is open takes its place as well.
  const late = [...accounts, account("late")];
  expect(to("late", "one", late).order.slice(0, 2)).toEqual(["late", "one"]);
});

test("«all» stands in the core's order: the default accounts, then the oldest", () => {
  const connected = [key, one, account("main", { is_default: true }), three];
  expect(rowOrder([], connected)).toEqual(["main", "one", "three", "key"]);
  expect(rowOrder(["three"], connected)[0]).toBe("three");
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

test("a list keeps no agent outside it, and «all» only one that a person named the account for", () => {
  const before = new Set(["one", "two"]);
  const choice = choiceOf(list(entry("one")), accounts);
  const now = [agent("one"), agent("two"), agent("key")];
  const named = (roleId: string) => roleId === "key" || roleId === "two";
  expect(leaving(choice, before, accounts, now, named)).toEqual({
    names: ["two", "key"],
    accounts: ["two", "key"],
    goOn: true,
    unstopped: [],
  });
  expect(outsideBefore(choice, before, accounts, now)).toEqual([]);

  const every = choiceOf(all, accounts);
  const left = (held: Set<string>, who: (roleId: string) => boolean = named) =>
    leaving(every, held, accounts, now, who).names;
  expect(outsideBefore(every, before, accounts, now)).toEqual(["key"]);
  expect(left(before)).toEqual([]);
  expect(left(before, nobody)).toEqual(["key"]);
  // The list held the key, so its agent was there by the list.
  expect(left(new Set(["one", "key"]))).toEqual(["key"]);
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
  // Neither on its subscription nor on a paid key.
  for (const kind of ["api_key", "subscription"] as const) {
    const qwen = account("qwen", { client: "qwen_code", kind });
    const connected = [one, qwen];
    const left = leaving(
      choiceOf(list(entry("one")), connected),
      new Set(["one", "qwen"]),
      connected,
      [agent("qwen")],
      nobody,
    );
    expect(left.names, kind).toEqual([]);
    expect(left.unstopped, kind).toEqual(["qwen_code"]);
  }
});

test("only accounts that adehq could pick count as unchecked", () => {
  const token = { state: "signed_in", method: "oauth_token" } as const;
  expect(
    uncheckedCharges([
      one,
      account("open", { overage: "unknown" }),
      account("paid", { overage: "possible" }),
      account("qwen", { client: "qwen_code", overage: "unknown" }),
      key,
      ...(["unknown", "none", "possible"] as const).map((overage) =>
        account(`token ${overage}`, {
          overage,
          sign_in: token as Common_Account["sign_in"],
        }),
      ),
    ]),
  ).toEqual({
    unchecked: 1,
    checked: 1,
    token: ["token unknown", "token none", "token possible"],
    unseen: [],
    of: 5,
  });
  // Antigravity never shows who pays, so an answer does not make adehq take it.
  const antigravity = (overage: Common_Account["overage"]) =>
    uncheckedCharges([
      one,
      account("google", { client: "antigravity", overage }),
    ]);
  const unseen = {
    unchecked: 0,
    checked: 1,
    token: [],
    unseen: ["antigravity"],
    of: 2,
  };
  expect(antigravity("unknown")).toEqual(unseen);
  expect(antigravity("none")).toEqual(unseen);
  // It charges extra, which its row says.
  expect(antigravity("possible")).toEqual({ ...unseen, unseen: [], of: 1 });
});

function automaticRows(
  accounts: readonly Common_Account[],
): AutomaticAccount[] {
  return accounts.flatMap((account) => {
    if (account.kind !== "subscription" || account.sign_in.method === "api_key")
      return [];
    const charge_note =
      account.client === "antigravity"
        ? "payer_unseen"
        : account.overage === "unknown"
          ? "unchecked"
          : account.overage === "possible"
            ? "possible"
            : null;
    const reason = charge_note
      ? charge_note === "payer_unseen"
        ? "billing_unverified"
        : "metered"
      : null;
    return [{ account_id: account.id, reason, charge_note }];
  });
}

test("the line over the list counts every subscription but one with a paid key", () => {
  let id = 0;
  const some = (count: number, overage: Common_Account["overage"]) =>
    Array.from({ length: count }, () => account(`${id++}`, { overage }));
  const by = (method: string) =>
    account(`by ${method}`, {
      overage: "unknown",
      sign_in: { state: "signed_in", method } as Common_Account["sign_in"],
    });
  const byKey = by("api_key");
  const says = (...accounts: Common_Account[]) =>
    chargesLine(accounts, automaticRows(accounts), ru.accounts);
  const eight = [
    ...some(3, "none"),
    ...some(3, "unknown"),
    ...some(2, "possible"),
  ];
  const three =
    "adehq сам выбирает только 3 из 8 аккаунтов. Ещё на 3 не проверено, возможна ли доплата после лимита.";
  expect(says(...eight)).toBe(three);
  expect(says(...eight, byKey, key)).toBe(three);
  expect(chargesLine(eight, automaticRows(eight), en.accounts)).toBe(
    "adehq picks only 3 of 8 accounts by itself. On 3 more it is not checked whether extra charges are possible after the limit.",
  );
  expect(
    says(...some(1, "none"), ...some(1, "unknown"), ...some(1, "possible")),
  ).toBe(
    "adehq сам выбирает только 1 из 3 аккаунтов. Ещё на одном не проверено, возможна ли доплата после лимита.",
  );

  // A sign-in that adehq does not know is asked about, so it counts.
  expect(says(...some(2, "none"), by("new_way"))).toBe(
    ru.accounts.choice.few(2, 3),
  );

  // Where it picks none, no count of the picked ones stands before.
  const google = account("google", { client: "antigravity" });
  expect(says(google, ...some(1, "unknown"), ...some(1, "possible"))).toBe(
    `Агентов запускать можно, а сам adehq эти аккаунты пока не выбирает. На одном из них не проверено, возможна ли доплата после лимита. ${ru.accounts.choice.unseen("Antigravity")}`,
  );
  expect(says(...some(2, "unknown"), ...some(1, "possible"))).toBe(
    ru.accounts.choice.noneChecked,
  );

  // Nothing is left to check.
  expect(says(google, ...some(1, "none"), ...some(1, "possible"))).toBe(
    `adehq сам выбирает только 1 из 3 аккаунтов. ${ru.accounts.choice.unseen("Antigravity")}`,
  );
  expect(says(...some(1, "none"), ...some(1, "possible"), byKey)).toBeNull();
});

test("a subscription with unverified billing is excluded from the core's automatic count", () => {
  const unverified = account("unverified", {
    client: "codex",
    overage: "none",
  });
  const rows: AutomaticAccount[] = [
    { account_id: one.id, reason: null, charge_note: null },
    {
      account_id: unverified.id,
      reason: "billing_unverified",
      charge_note: null,
    },
  ];
  expect(chargesLine([one, unverified], rows, en.accounts)).toBe(
    "adehq picks only 1 of 2 accounts by itself.",
  );
});

test("the automatic count waits for the cold Codex catalogue", () => {
  const rows: AutomaticAccount[] = [
    { account_id: one.id, reason: null, charge_note: null },
    {
      account_id: two.id,
      reason: null,
      charge_note: null,
      catalogue_pending: true,
    },
    { account_id: three.id, reason: "billing_unverified", charge_note: null },
  ];
  expect(chargesLine([one, two, three], rows, en.accounts)).toBeNull();
  delete rows[1]!.catalogue_pending;
  expect(chargesLine([one, two, three], rows, en.accounts)).toBe(
    "adehq picks only 2 of 3 accounts by itself.",
  );
});

test("an account on a token takes over no agent of another", () => {
  const sign_in = {
    state: "signed_in",
    method: "oauth_token",
  } as Common_Account["sign_in"];
  expect(pickable(one)).toBe(true);
  expect(pickable(account("token", { sign_in }))).toBe(false);
});

test("adehq takes no account where the core refuses the start", () => {
  const by = (method: string, client: Common_Account["client"]) =>
    account("refused", {
      client,
      sign_in: { state: "signed_in", method } as Common_Account["sign_in"],
    });
  const folder = (home: Partial<Common_Account["home"]>) =>
    account("refused", { home: { state: "ok", ...home } as never });
  const refused = {
    "a key of Claude Code": by("api_key", "claude_code"),
    "a key of Codex": by("apiKey", "codex"),
    Antigravity: account("refused", { client: "antigravity" }),
    paused: account("refused", { limit_ceiling_percent: 0 }),
    "no folder": folder({ state: "missing" }),
    "another folder": folder({ changed: true }),
  };
  const taken = Object.entries(refused).filter(([, one]) => pickable(one));
  expect(taken.map(([name]) => name)).toEqual([]);
  expect(pickable(by("chatgpt", "codex"))).toBe(true);
  expect(pickable(account("half", { limit_ceiling_percent: 50 }))).toBe(true);

  // An account on hold takes nobody over until the hold ends.
  const goes = (held: string) =>
    leaving(
      choiceOf(list(entry("one")), accounts),
      new Set(["one", "two"]),
      accounts,
      [agent("two")],
      nobody,
      (id) => id === held,
    ).goOn;
  expect([goes("three"), goes("one")]).toEqual([true, false]);
});

test("the lines of the choice follow how many accounts and agents there are", () => {
  const [russian, english] = [ru.accounts.choice, en.accounts.choice];
  const token = "подключён по токену, и adehq не видит, чья это подписка.";
  expect(russian.few(2, 3)).toBe(
    "adehq сам выбирает только 2 из 3 аккаунтов. Ещё на одном не проверено, возможна ли доплата после лимита.",
  );
  expect(russian.few(1, 8)).toBe(
    "adehq сам выбирает только 1 из 8 аккаунтов. Ещё на 7 не проверено, возможна ли доплата после лимита.",
  );
  expect(russian.few(20, 21)).toContain("только 20 из 21 аккаунта. ");
  expect(russian.few(2, 3, ["X"])).toBe(
    `adehq сам выбирает только 2 из 3 аккаунтов. Аккаунт «X» ${token}`,
  );
  expect(russian.few(1, 3, ["X"])).toBe(
    `adehq сам выбирает только 1 из 3 аккаунтов. Ещё на одном не проверено, возможна ли доплата после лимита. Аккаунт «X» ${token}`,
  );
  const unseen = "Не удалось подтвердить подписку Antigravity.";
  expect(russian.few(1, 2, [], ["Antigravity"])).toBe(
    `adehq сам выбирает только 1 из 2 аккаунтов. ${unseen}`,
  );
  expect(russian.few(0, 3, ["X"], ["Antigravity"])).toBe(
    `Агентов запускать можно, а сам adehq эти аккаунты пока не выбирает. На одном из них не проверено, возможна ли доплата после лимита. Аккаунт «X» ${token} ${unseen}`,
  );
  expect(english.few(1, 2, [], ["Antigravity"])).toBe(
    "adehq picks only 1 of 2 accounts by itself. Could not confirm the Antigravity subscription.",
  );
  expect(russian.few(0, 4, ["X", "Y"])).toBe(
    "Агентов запускать можно, а сам adehq эти аккаунты пока не выбирает. На 2 из них не проверено, возможна ли доплата после лимита. Аккаунты «X» и «Y» подключены по токену, и adehq не видит, чьи это подписки.",
  );
  expect(english.few(2, 3)).toBe(
    "adehq picks only 2 of 3 accounts by itself. On one more it is not checked whether extra charges are possible after the limit.",
  );
  expect(english.few(1, 3, ["X"])).toBe(
    "adehq picks only 1 of 3 accounts by itself. On one more it is not checked whether extra charges are possible after the limit. The account “X” is connected by a token, and adehq cannot tell whose subscription it is.",
  );

  expect(russian.moves(["A"])).toBe(
    "Этот агент закончит ход и перейдёт на другой отмеченный аккаунт, а если места нет, остановится: A.",
  );
  expect(russian.moves(["A", "B"])).toContain("Эти агенты закончат ход");
  expect(russian.movesAll(["A"])).toContain("перейдёт на другую подписку");
  expect(russian.stops(["A"])).toBe("Остановится в конце хода: A.");
  expect(russian.stops(["A", "B"])).toBe("Остановятся в конце хода: A, B.");
  expect(russian.unticked(["S"])).toBe("Аккаунт «S» больше не отмечен.");
  expect(russian.keyLeft(["S"])).toBe(
    "Аккаунт «S» не входит во «все подписки».",
  );
  expect(english.moves(["A"])).toContain("This agent will finish its turn");
  expect(english.movesAll(["A", "B"])).toContain("These agents will finish");
  expect(english.stops(["A"])).toBe("Will stop at the end of its turn: A.");
  expect(russian.nowListed(["A"], false)).not.toContain("первом из них");
  expect(russian.nowListed(["A", "B"], false)).toContain("первом из них");
  expect(russian.moveHint).not.toContain("Доплат не будет");
});

test("a changed limit is kept on a chosen account only", () => {
  const choice = choiceOf(list(entry("one")), accounts);
  expect(changed(choice, "one", { week: 25 }).chosen.one!.week).toBe(25);
  expect(changed(choice, "two", { week: 25 })).toBe(choice);
});

test("the plan does not promise a restart on Antigravity with Google Cloud enabled", () => {
  const agy = account("Antigravity", {
    client: "antigravity",
    extra_charges: { source: "antigravity_settings" },
  });
  expect(pickable(agy)).toBe(true);
  expect(pickable({ ...agy, antigravity_google_cloud: true })).toBe(false);
});
