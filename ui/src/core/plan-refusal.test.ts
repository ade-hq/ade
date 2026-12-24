// Why a project's plan started nothing (ADE-631; docs/contracts/pick.md). A wrong cause sends the
// person to look for an account that is there, or to wait for a reset that brings none.
import { expect, test } from "vitest";
import { strings } from "../strings";
import { reasonText } from "./errors";
import { planRefusal, planRefusalText } from "./holds";
import { saysNoRoom, type LaunchPreview } from "./launch-account";

const until = "2026-12-24T10:25:00Z";
const later = "2026-12-24T15:00:00Z";
const row = (reasons: string[], client = "codex") => ({
  account_id: "any",
  client,
  model: "any",
  effort: "high",
  reasons,
});
const refused = (candidates?: object[], retry_at?: string) =>
  planRefusal("no_account", {
    reason: "no_eligible_option",
    ...(candidates ? { candidates } : {}),
    ...(retry_at ? { retry_at } : {}),
  });

test.each([
  "vendor_limit_reached",
  "stopped_at_limit",
  "ceiling_reached",
  "share_reached",
  "overflow_maximum_exceeded",
  "no_room",
  "reserve_reached",
  "new_worker_room",
  "high_risk_margin",
])("%s is a limit, with the time that the core gives", (reason) => {
  expect(refused([row([reason])], until)).toEqual({ cause: "limits", until });
  expect(refused([row([reason])])).toEqual({ cause: "limits" });
});

test.each([
  "limits_unknown",
  "vendor_limit_unknown",
  "ceiling_unknown",
  "share_unknown",
  "overflow_maximum_unknown",
])("%s is a limit that was not read", (reason) => {
  expect(refused([row([reason])])).toEqual({ cause: "unread" });
});

test.each(["signed_out", "expired"])("%s needs a sign-in", (reason) => {
  // Nobody reads the limits of an account that is signed out.
  expect(refused([row([reason, "limits_unknown"])])).toEqual({
    cause: "sign_in",
  });
});

test("the account that comes back by itself speaks first, wherever it stands", () => {
  const limit = row(["vendor_limit_reached", "no_room"]);
  const unread = row(["limits_unknown"], "claude_code");
  const signedOut = row(["signed_out", "limits_unknown"]);
  const other = row(["model_paused"]);
  const none = row(["no_account_in_plan"], "qwen_code");
  const all = [none, other, signedOut, unread, limit];
  expect(refused(all, until)).toEqual({ cause: "limits", until });
  expect(refused(all.slice(0, 4))).toEqual({ cause: "unread" });
  expect(refused(all.slice(0, 3))).toEqual({ cause: "sign_in" });
  expect(refused(all.slice(0, 2))).toEqual({ cause: "other" });
});

test("an account that comes back without a sign-in goes before one that needs it", () => {
  const signedOut = row(["signed_out", "limits_unknown"]);
  expect(refused([signedOut, row(["burst_cap"])], until)).toEqual({
    cause: "other",
    until,
  });
});

test("a limit is not the cause where its reset would not help", () => {
  expect(refused([row(["signed_out", "vendor_limit_reached"])])).toEqual({
    cause: "sign_in",
  });
  expect(refused([row(["model_paused", "vendor_limit_reached"])])).toEqual({
    cause: "other",
  });
  // Beside a pause or an overloaded model it still is: all of them end.
  for (const passing of ["account_held", "capacity_block", "burst_cap"])
    expect(refused([row(["no_room", passing])], later)).toEqual({
      cause: "limits",
      until: later,
    });
});

test("a plan without an account of the only client names the client", () => {
  const none = (client?: string) => row(["no_account_in_plan"], client);
  expect(refused([none()])).toEqual({ cause: "no_account", client: "Codex" });
  expect(refused([none(), none("claude_code")])).toEqual({ cause: "other" });
  expect(refused([none("later_client")])).toEqual({ cause: "other" });
});

test("a refusal without a known reason claims none", () => {
  expect(refused([])).toEqual({ cause: "other" });
  expect(refused()).toEqual({ cause: "other" });
  expect(refused([row(["burst_cap"])], until)).toEqual({
    cause: "other",
    until,
  });
  expect(
    planRefusal("no_account", { reason: "review_subject_required" }),
  ).toEqual({ cause: "other" });
});

test("a start without a plan, and every other error, is not the plan's", () => {
  expect(planRefusal("no_account", { client: "codex" })).toBeUndefined();
  expect(
    planRefusal("no_account", { client: "codex", reason: "no_default" }),
  ).toBeUndefined();
  expect(
    planRefusal("account_unusable", { reason: "vendor_limit_reached" }),
  ).toBeUndefined();
});

test("each cause has its line, and a restart says that the agent works on", () => {
  const words = strings.core.planRefused;
  const said = (reasons: string[], running: boolean, retry_at?: string) =>
    planRefusalText(
      "no_account",
      { reason: "no_eligible_option", candidates: [row(reasons)], retry_at },
      running,
    );
  for (const running of [false, true]) {
    expect(said(["no_room"], running, until)).toBe(
      words.limits(running, until),
    );
    expect(said(["limits_unknown"], running)).toBe(words.unread(running));
    expect(said(["signed_out"], running)).toBe(words.signIn(running));
    expect(said(["burst_cap"], running, until)).toBe(
      words.other(running, until),
    );
    expect(said(["no_account_in_plan"], running)).toBe(
      strings.core.launchAccount.chosenClient.noAccount("Codex"),
    );
  }
  expect(words.limits(true)).not.toBe(words.limits(false));
});

test("an unread limit does not hide the time at which another account comes back", () => {
  const words = strings.core.planRefused;
  const details = {
    reason: "no_eligible_option",
    candidates: [row(["limits_unknown"]), row(["burst_cap"], "claude_code")],
    retry_at: until,
  };
  expect(planRefusal("no_account", details)).toEqual({
    cause: "unread",
    until,
  });
  for (const running of [false, true]) {
    const time = words.other(running, until).slice(words.other(running).length);
    expect(time).not.toBe("");
    expect(planRefusalText("no_account", details, running)).toBe(
      words.unread(running) + time,
    );
  }
});

test("a hold, an overload, a slowdown, a chosen client and a pause keep their own lines", () => {
  const limit = row(["vendor_limit_reached"]);
  const own: Record<string, unknown>[] = [
    { candidates: [limit, { ...row(["account_held"]), until }] },
    { candidates: [limit, { ...row(["capacity_block"]), until }] },
    { candidates: [limit], slowed_from: { reason: "no_room" } },
    { candidates: [limit], client: "codex" },
    { reason: "project_paused" },
  ];
  for (const details of own) {
    const all = { reason: "no_eligible_option", retry_at: until, ...details };
    expect(planRefusalText("no_account", all)).toBeUndefined();
    expect(planRefusalText("no_account", all, true)).toBeUndefined();
    expect(reasonText("no_account", all)).toBeDefined();
  }
});

test("without a plan, no default account is not the same as no account", () => {
  const client = "codex";
  expect(reasonText("no_account", { client, reason: "no_default" })).toBe(
    strings.core.noDefaultAccount,
  );
  expect(reasonText("no_account", { client })).toBeUndefined();
});

test("only a line with the time of a reset takes the place of the plan's row", () => {
  const without = (reason: string, retry_at: string | null = until) =>
    ({ next: null, reason, retry_at }) as LaunchPreview;
  expect(saysNoRoom(without("vendor_limit_reached"))).toBe(true);
  expect(saysNoRoom(without("vendor_limit_reached", null))).toBe(false);
  // The row links to the hold, and names a sign-in.
  for (const reason of ["account_held", "signed_out", "project_paused"])
    expect(saysNoRoom(without(reason))).toBe(false);
  const next = { account_id: "any", client: "codex" };
  expect(
    saysNoRoom({ next, reason: null, retry_at: null } as LaunchPreview),
  ).toBe(false);
});
