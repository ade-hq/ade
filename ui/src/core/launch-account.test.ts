import { createRoot, createSignal, flush } from "solid-js";
import { expect, test } from "vitest";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import { CoreError } from "../ipc/client";
import type {
  Common_Account,
  Common_AccountClient,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  accountOptions,
  accountsOf,
  askedClient,
  changedAccount,
  resumeAfterChange,
  changedOn,
  choiceReason,
  clientAtLimit,
  createClientPick,
  createNamedModel,
  launchErrorText,
  launchLine,
  newSessionPair,
  chargedHint,
  planItem,
  planPick,
  refusedBeforePress,
  shownAccount,
  shownArgs,
  startsNobody,
  unnamedReason,
  withCharged,
  type AttemptedLaunch,
  type LaunchPreview,
} from "./launch-account";

const text = strings.core.launchAccount;
const until = "2026-12-24T10:00:00Z";
const name = (id: string) => id.toUpperCase();

function preview(
  next: string | null,
  choice?: { applies?: boolean; reason?: string; retry_at?: string },
): LaunchPreview {
  return {
    next: next && { account_id: next, client: "codex" },
    choice: choice
      ? {
          account_id: "mine",
          client: "codex",
          applies: choice.applies ?? true,
          reason: choice.reason ?? null,
          retry_at: choice.retry_at ?? null,
        }
      : null,
  } as unknown as LaunchPreview;
}

function refusal(details: Record<string, unknown>) {
  return new CoreError({
    code: "account_unusable",
    message: "refused",
    retryable: false,
    admitted: false,
    details,
  } as ConstructorParameters<typeof CoreError>[0]);
}

test("a new session names the plan's account or the person's own", () => {
  expect(launchLine(preview("a"), "new", "b", name)).toBe(text.newByPlan("A"));
  expect(launchLine(preview("a", {}), "new", "b", name)).toBe(
    text.newChosen("MINE"),
  );
  expect(launchLine(preview(null), "new", "b", name)).toBe(text.byPlanNone);
  expect(launchLine(undefined, "new", "b", name)).toBeUndefined();
});

test("a paused project is said before the press, with the account or without one", () => {
  const paused = strings.core.paused;
  const held = (shown: LaunchPreview): LaunchPreview => ({
    ...shown,
    reason: "project_paused",
  });
  expect(launchLine(held(preview(null, {})), "new", "b", name)).toBe(
    paused.starts(text.newChosen("MINE")),
  );
  expect(launchLine(held(preview("a")), "resume", "a", name)).toBe(
    paused.starts(text.same("A")),
  );
  expect(launchLine(held(preview(null)), "new", "b", name)).toBe(paused.noPlan);
  expect(
    launchLine(held(preview(null)), "new", "b", name, paused.noPlanHere),
  ).toBe(paused.noPlanHere);
  expect(
    launchLine(
      held(preview(null, { applies: false })),
      "resume",
      undefined,
      name,
    ),
  ).toBe(paused.noPlan);
  expect(planItem(held(preview(null)), name)).toBe(paused.planItem);
  expect(shownArgs(held(preview(null, {})))).toEqual({
    expect_account_id: "mine",
  });
});

test("the same session says where it goes and what became of the choice", () => {
  const line = (shown: LaunchPreview) => launchLine(shown, "resume", "a", name);
  expect(line(preview("a"))).toBe(text.same("A"));
  expect(line(preview("b"))).toBe(text.sameMoved("B"));
  expect(line(preview("a", {}))).toBe(text.sameChosen("MINE"));
  expect(line(preview("a", { applies: false }))).toBe(
    text.sameNotCarried("A", "MINE"),
  );
});

test("a choice without room is said before the press", () => {
  const held = preview("a", { reason: "account_held", retry_at: until });
  expect(launchLine(held, "new", "a", name)).toBe(
    text.chosenBlocked("MINE", text.reasons.held(until)),
  );
});

test("a press on a choice without room is refused in the core's own words", () => {
  const full = preview("a", {
    reason: "vendor_limit_reached",
    retry_at: until,
  });
  expect(launchErrorText(refusedBeforePress(full, "role"), name)).toBe(
    text.refused("MINE", text.reasons.limitUntil(until)),
  );
  // With room, for a session it does not apply to, or unknown: the core is asked.
  expect(refusedBeforePress(preview("a", {}), "role")).toBeUndefined();
  const stays = preview("a", { applies: false, reason: "share_reached" });
  expect(refusedBeforePress(stays, "role")).toBeUndefined();
  expect(refusedBeforePress(undefined, "role")).toBeUndefined();
});

test("the press sends the account that was shown", () => {
  expect(shownArgs(preview("a"))).toEqual({ expect_account_id: "a" });
  expect(shownArgs(preview("a", {}))).toEqual({ expect_account_id: "mine" });
  expect(shownArgs(preview("a", { applies: false }))).toEqual({
    expect_account_id: "a",
  });
  expect(shownAccount(preview("a", {}), true)).toBe("a");
  expect(shownArgs(preview(null))).toEqual({});
  expect(shownArgs(undefined)).toEqual({});
});

test("the list's first item is the plan, whatever the person chose", () => {
  expect(planItem(preview("a", {}), name)).toBe(text.byPlan("A"));
  expect(planItem(preview(null, {}), name)).toBe(text.byPlanNone);
});

test("a refusal names the person's account and its reason", () => {
  const chosen = { chosen_by: "person", account_id: "mine", role_id: "role" };
  expect(
    launchErrorText(
      refusal({ ...chosen, reason: "vendor_limit_reached", resets_at: until }),
      name,
    ),
  ).toBe(text.refused("MINE", text.reasons.limitUntil(until)));
  expect(
    launchErrorText(refusal({ ...chosen, reason: "share_reached" }), name),
  ).toBe(text.refused("MINE", text.reasons.share));
  // The earlier agent works on.
  expect(
    launchErrorText(
      refusal({ ...chosen, reason: "share_reached" }),
      name,
      true,
    ),
  ).toBe(text.refusedRunning("MINE", text.reasons.share));
  // The account of a request that the person did not choose keeps its own words.
  expect(
    launchErrorText(
      refusal({ account_id: "mine", reason: "signed_out" }),
      name,
    ),
  ).toBeUndefined();
  expect(launchErrorText(new Error("lost"), name)).toBeUndefined();
});

test("a refused replacement says that the agent was not replaced, in every line about it", () => {
  const starts = {
    ru: ["Агент не заменён", "Агент не перезапущен"],
    en: ["The agent was not replaced", "The agent was not restarted"],
  } as const;
  for (const [language, core] of [
    ["ru", ru.core],
    ["en", en.core],
  ] as const) {
    const { launchAccount, overloaded, slowed, planRefused } = core;
    const lines = (replacing?: boolean) => [
      launchAccount.refusedRunning("A", "B", replacing),
      launchAccount.changedRunning("A", "B", replacing),
      overloaded.noneFreeRunning("M", undefined, replacing),
      slowed.noneFreeRunning(undefined, replacing),
      planRefused.limits(true, undefined, replacing),
      planRefused.unread(true, undefined, replacing),
      planRefused.signIn(true, replacing),
      planRefused.other(true, undefined, replacing),
    ];
    const [replaced, restarted] = starts[language];
    const [replacements, restarts] = [lines(true), lines()];
    for (const line of replacements) expect(line).toContain(replaced);
    // The rest of the line is the same.
    expect(
      replacements.map((line) => line.replace(replaced, restarted)),
    ).toEqual(restarts);
  }
  const refused = refusal({
    chosen_by: "person",
    account_id: "mine",
    reason: "share_reached",
  });
  expect(launchErrorText(refused, name, true, true)).toBe(
    text.refusedRunning("MINE", text.reasons.share, true),
  );
});

test("a plan's answer without an account starts nobody, unless a chosen account applies", () => {
  expect(startsNobody(undefined)).toBe(false);
  expect(startsNobody(preview("a"))).toBe(false);
  expect(startsNobody(preview(null))).toBe(true);
  expect(startsNobody(preview(null, {}))).toBe(false);
  // Back on the plan's item, or with a choice that does not count, only the plan gives an account.
  expect(startsNobody(preview(null, {}), true)).toBe(true);
  expect(startsNobody(preview(null, { applies: false }))).toBe(true);
  expect(
    startsNobody({
      ...preview(null),
      reason: "project_paused",
    } as LaunchPreview),
  ).toBe(false);
});

test("the resume button offers the new account only when no choice would be cleared", () => {
  const args = {
    role_id: "role",
    session: "resume",
    expect_generation: 1,
    expect_account_id: "b",
  } as const;
  const error = refusal({
    reason: "account_changed",
    expected_account_id: "b",
    account_id: "c",
  });
  const retry = resumeAfterChange({ op: "agent.relaunch", args }, error);
  expect(retry?.role).toBe("role");
  expect(retry?.offer(undefined)).toBeUndefined();
  expect(retry?.offer(preview("b", {}))).toBeUndefined();
  expect(retry?.offer(preview("b", { applies: false }))).toBeUndefined();
  expect(retry?.offer(preview("b"))).toBe("c");
  expect(
    resumeAfterChange(
      { op: "agent.relaunch", args: { ...args, account_id: "b" } },
      error,
    ),
  ).toBeUndefined();
  expect(
    resumeAfterChange(
      { op: "agent.relaunch", args: { ...args, by_plan: true } },
      error,
    ),
  ).toBeUndefined();
});

test("an account that changed names both", () => {
  const changed = refusal({
    reason: "account_changed",
    expected_account_id: "a",
    account_id: "b",
  });
  expect(launchErrorText(changed, name)).toBe(text.changed("A", "B"));
  expect(launchErrorText(changed, name, true)).toBe(
    text.changedRunning("A", "B"),
  );
  expect(changedAccount(changed)).toBe("b");
  expect(changedAccount(refusal({ account_id: "b" }))).toBeUndefined();
});

test("a reason the app has no words for is still a sentence", () => {
  expect(choiceReason("something_new", null)).toBe(text.reasons.unavailable);
  expect(choiceReason("vendor_limit_reached", null)).toBe(text.reasons.limit);
});

test("a new session runs the plan's client and model, or the chosen account's client", () => {
  const role = { client: "codex", model: "gpt-5.6" } as const;
  const next = { client: "claude_code", model: "claude-opus-5-6" } as const;
  const byPlan = { ...preview("a"), next } as LaunchPreview;
  expect(newSessionPair(byPlan, role)).toEqual(next);
  expect(newSessionPair(preview(null), role)).toBeUndefined();
  expect(newSessionPair(undefined, role)).toBeUndefined();
  // The chosen account is Codex: the role's own model goes with its own client only.
  const chosen = { ...preview("a", {}), next } as LaunchPreview;
  expect(newSessionPair(chosen, role)).toEqual(role);
  expect(newSessionPair(chosen, next)).toEqual({
    client: "codex",
    model: null,
  });
  const other = { ...preview("a", { applies: false }), next } as LaunchPreview;
  expect(newSessionPair(other, role)).toEqual(next);
});

// ADE-620 (pick.md, "A start on a chosen client").
test("the plan's item says what the plan lacks for a picked client", () => {
  const without = (reason: string, retry_at?: string) =>
    ({ next: null, reason, retry_at: retry_at ?? null }) as LaunchPreview;
  const { chosenClient } = text;
  const cases: [LaunchPreview, string, string][] = [
    [
      without("vendor_limit_reached", until),
      text.byPlanNone,
      chosenClient.noRoom("Codex", until),
    ],
    [
      without("no_account_in_plan"),
      text.byPlanNoAccountOf("Codex"),
      chosenClient.noAccount("Codex"),
    ],
    // The form locks the model there, so its line does not offer to choose one.
    [
      without("client_not_in_table"),
      text.byPlanNoModelFor("Codex"),
      chosenClient.noModelLocked("Codex"),
    ],
  ];
  for (const [shown, item, line] of cases) {
    expect(planItem(shown, name, "codex")).toBe(item);
    expect(unnamedReason(shown, "codex")).toBe(line);
    // Nobody picked a client: as before, with the time that the core gives (ADE-631).
    expect(planItem(shown, name)).toBe(text.byPlanNone);
    expect(unnamedReason(shown)).toBe(
      shown.retry_at ? text.byPlanNoneUntil(shown.retry_at) : text.byPlanNone,
    );
  }
  // A pause is of the whole project, whatever client is picked.
  const paused = without("project_paused");
  expect(unnamedReason(paused, "codex")).toBe(unnamedReason(paused));
});

test("the plan gives the model alone when the person picked the client", () => {
  const next = {
    account_id: "a",
    client: "codex",
    model: "gpt-5.6",
  } as NonNullable<LaunchPreview["next"]>;
  expect(planPick(next, "a", undefined)).toBe(
    text.planPick("Codex", "GPT-5.6"),
  );
  expect(planPick(next, "a", undefined, "codex")).toBe(
    text.planModel("GPT-5.6"),
  );
  expect(planPick(next, "b", undefined, "codex")).toBeUndefined();
});

test("an account that changed counts only for the client its start was made on", () => {
  const error = refusal({ reason: "account_changed", account_id: "b" });
  const start = (args: object) =>
    ({ op: "agent.start", args }) as unknown as AttemptedLaunch;
  const chosen = start({ client: "codex", client_chosen: true });
  const given = start({ client: "codex" });
  expect(changedOn("codex", error, chosen)).toBe("b");
  expect(changedOn("claude_code", error, chosen)).toBeUndefined();
  expect(changedOn(undefined, error, chosen)).toBeUndefined();
  expect(changedOn(undefined, error, given)).toBe("b");
  expect(changedOn("codex", error, given)).toBeUndefined();
  // The preview behind «Начать по плану» asks for the same start.
  const args = (attempted: AttemptedLaunch) =>
    attempted.op === "agent.start" ? askedClient(attempted.args) : undefined;
  expect(args(chosen)).toEqual({ client: "codex" });
  expect(args(given)).toEqual({});
});

test("the accounts of every client stand under its name, one client after another", () => {
  const account = (id: string, client: Common_AccountClient) =>
    ({ id, client, label: id.toUpperCase() }) as Common_Account;
  const listed = [
    account("a", "codex"),
    account("b", "claude_code"),
    account("c", "codex"),
  ];
  const all = accountsOf(listed, ["claude_code", "codex"]);
  expect(accountOptions(all, true)).toEqual([
    {
      value: "b",
      label: "B",
      group: "Claude Code",
      hint: strings.core.limitLeft.unknown,
      description: strings.core.limitLeft.unknown,
    },
    {
      value: "a",
      label: "A",
      group: "Codex",
      hint: strings.core.limitLeft.unknown,
      description: strings.core.limitLeft.unknown,
    },
    {
      value: "c",
      label: "C",
      group: "Codex",
      hint: strings.core.limitLeft.unknown,
      description: strings.core.limitLeft.unknown,
    },
  ]);
  expect(accountOptions(accountsOf(listed, ["claude_code"]), false)).toEqual([
    {
      value: "b",
      label: "B",
      hint: strings.core.limitLeft.unknown,
      description: strings.core.limitLeft.unknown,
    },
  ]);
});

test("a named model holds on the client it was named on", () => {
  let client: Common_AccountClient = "claude_code";
  const named = createNamedModel(() => client);
  named.setModel("claude-opus-5-5");
  flush();
  named.setEffort("high");
  flush();
  expect([named.model(), named.effort()]).toEqual(["claude-opus-5-5", "high"]);
  client = "codex";
  expect([named.model(), named.effort()]).toEqual(["", ""]);
  client = "claude_code";
  expect(named.model()).toBe("claude-opus-5-5");
  named.clear();
  flush();
  expect(named.model()).toBe("");
});

test("a start form opens on the client chosen before, and a pick holds until a newer choice", () => {
  // As in the window, the effects run and the person picks outside the form's owner.
  const { picked, pick, setSaved, dispose } = createRoot((dispose) => {
    const [saved, setSaved] = createSignal<Common_AccountClient | undefined>(
      "claude_code",
    );
    const [picked, pick] = createClientPick(saved);
    return { picked, pick, setSaved, dispose };
  });
  flush();
  expect(picked()).toBe("claude_code");
  pick("codex");
  flush();
  expect(picked()).toBe("codex");
  // By the plan is a pick too: the client chosen before does not come back.
  pick(undefined);
  flush();
  expect(picked()).toBeUndefined();
  setSaved("qwen_code");
  flush();
  expect(picked()).toBe("qwen_code");
  dispose();
});

test("roles that are not read leave the pick of a start form alone", () => {
  const { picked, pick, setSaved, dispose } = createRoot((dispose) => {
    const [saved, setSaved] = createSignal<
      Common_AccountClient | null | undefined
    >();
    const [picked, pick] = createClientPick(saved);
    return { picked, pick, setSaved, dispose };
  });
  const read = (next: Common_AccountClient | null | undefined) => {
    setSaved(next);
    flush();
    return picked();
  };
  flush();
  expect(picked()).toBeUndefined();
  pick("codex");
  flush();
  // The first list comes after the pick, and what it names was saved before it.
  expect(read("claude_code")).toBe("codex");
  // The connection goes and comes with the same list.
  expect(read(undefined)).toBe("codex");
  expect(read("claude_code")).toBe("codex");
  // By the plan is a pick too.
  pick(undefined);
  flush();
  expect(read(undefined)).toBeUndefined();
  expect(read("claude_code")).toBeUndefined();
  // Another choice was saved while the connection was gone.
  expect(read(undefined)).toBeUndefined();
  expect(read("qwen_code")).toBe("qwen_code");
  // A form that nobody touched keeps what was read last.
  expect(read(undefined)).toBe("qwen_code");
  // The choice went back to the plan, and then somebody chose again.
  pick("codex");
  flush();
  expect(read(null)).toBeUndefined();
  pick("codex");
  flush();
  expect(read("claude_code")).toBe("claude_code");
  dispose();
});

test("the client field says nothing of a limit until the plan is read", () => {
  const words = strings.terminal.single;
  const { codex } = strings.accounts.clients;
  expect(clientAtLimit(undefined, "codex", false)).toBeUndefined();
  expect(clientAtLimit(undefined, undefined, true)).toBeUndefined();
  expect(clientAtLimit("waits", "codex", false)).toBe(words.clientWaits(codex));
  expect(clientAtLimit("keeps_client", "codex", false)).toBe(
    words.clientStays(codex),
  );
  expect(clientAtLimit("changes_client", undefined, true)).toBe(
    words.clientFromPlan,
  );
  expect(clientAtLimit("keeps_client", undefined, true)).toBeUndefined();
  expect(clientAtLimit("changes_client", undefined, false)).toBeUndefined();
});

// ADE-946: the only account has room, and only the person starts an agent on it.
test("a plan that leaves its account to the person says so, not that none has room", () => {
  const listed = (id: string) =>
    ({
      id,
      label: name(id),
      kind: "subscription",
      client: "claude_code",
      overage: "possible",
      sign_in: { state: "signed_in", method: "claude.ai" },
    }) as Common_Account;
  const answer = (ids: string[], retry_at: string | null = null) =>
    withCharged(
      {
        next: null,
        reason: "metered",
        retry_at,
        skipped: ids.map((account_id) => ({ account_id, reason: "metered" })),
      } as unknown as Parameters<typeof withCharged>[0],
      { list: () => ids.map(listed) },
    );
  const { leftToPerson } = strings.accounts.extraCharges;
  const one = answer(["a"]);
  for (const chosen of [undefined, "claude_code"] as const) {
    // The list asks for an account, and the sentence stands under it.
    expect(planItem(one, name, chosen)).toBe(strings.wizard.core.pickAccount);
    expect(unnamedReason(one, chosen)).toBe(`${leftToPerson(["A"])}.`);
  }
  expect(chargedHint(one)).toBe(`${leftToPerson(["A"])}.`);
  expect(chargedHint(preview("a"))).toBeUndefined();
  expect(launchLine(one, "new", undefined, name)).toBe(
    `${leftToPerson(["A"])}.`,
  );
  // Another account waits for its limit: the person can act on this one now, so only it is named.
  expect(unnamedReason(answer(["a"], until))).toBe(`${leftToPerson(["A"])}.`);
  // An answer with an account has nothing to explain.
  const named = preview("a");
  expect(withCharged(named, { list: () => [listed("a")] })).toBe(named);
});

// An answer that nothing extra is charged leaves the token where it was, and so does the form's line.
test("a plan that passes over a token names it, answered or not", () => {
  const { leftByToken } = strings.accounts.extraCharges;
  for (const [overage, reason] of [
    ["unknown", "metered"],
    ["none", "billing_unverified"],
  ] as const) {
    const own = {
      id: "a",
      label: "A",
      kind: "subscription",
      client: "claude_code",
      overage,
      sign_in: { state: "signed_in", method: "oauth_token" },
    } as Common_Account;
    const answer = withCharged(
      {
        next: null,
        reason,
        retry_at: null,
        skipped: [{ account_id: "a", reason }],
      } as unknown as Parameters<typeof withCharged>[0],
      { list: () => [own] },
    );
    expect(planItem(answer, name)).toBe(strings.wizard.core.pickAccount);
    expect(chargedHint(answer)).toBe(`${leftByToken(["A"])}.`);
    expect(unnamedReason(answer, "claude_code")).toBe(`${leftByToken(["A"])}.`);
  }
});

test("the words of a token follow how many accounts there are", () => {
  const words = (catalog: typeof ru) => catalog.accounts.extraCharges;
  expect(words(ru).byToken(["A"])).toBe(
    "Аккаунт «A» подключён по токену, и adehq не видит, чья это подписка, поэтому не выбирает его сам. Можно запустить на нём.",
  );
  expect(words(ru).leftByToken(["A", "B"])).toBe(
    "Аккаунты «A» и «B» подключены по токену, и adehq не видит, чьи это подписки, поэтому не выбирает их сам",
  );
  expect(words(en).leftByToken(["A", "B"])).toBe(
    "The accounts “A” and “B” are connected by a token, and adehq cannot tell whose subscriptions they are, so it does not choose them on its own",
  );
  expect(words(en).byToken(["A"])).toBe(
    "The account “A” is connected by a token, and adehq cannot tell whose subscription it is, so it does not choose it on its own. You can start on it.",
  );
});

test("the names of the accounts are joined, and of many only three are said", () => {
  const { leftToPerson } = ru.accounts.extraCharges;
  expect(leftToPerson(["A", "B"])).toContain("На аккаунтах «A» и «B» возможна");
  expect(leftToPerson(["A", "B", "C"])).toContain("«A», «B» и «C» возможна");
  expect(leftToPerson(["A", "B", "C", "D", "E"])).toContain(
    "«A», «B», «C» и ещё 2 возможна",
  );
  expect(en.accounts.extraCharges.leftToPerson(["A", "B"])).toContain(
    "on “A” and “B”, so",
  );
});
