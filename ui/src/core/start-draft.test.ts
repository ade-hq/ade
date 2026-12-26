// ADE-670: what a start form keeps when its lists are read again.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import type { Terminals_PastSession } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  createHandDraft,
  createReplaceDraft,
  createStartDraft,
  goneAccount,
  goneChoice,
  sessionOf,
} from "./start-draft";

const row = (
  session_id: string,
  more: Partial<Terminals_PastSession> = {},
): Terminals_PastSession => ({
  client: "claude_code",
  session_id,
  account_id: null,
  worktree_id: null,
  title: session_id,
  last_activity: "2026-12-24T10:00:00Z",
  live: false,
  can_move_to_plan: true,
  ...more,
});
const own = (id: string | undefined, fresh = false, carry = false) => ({
  client: "claude_code" as const,
  fresh,
  carry,
  row:
    id === undefined
      ? undefined
      : { session_id: id, account_id: null, title: id },
});

test("the newest session that nobody has open is offered until a person chooses", () => {
  const open = row("open", { live: true });
  const newest = row("newest");
  const rows = [open, newest, row("older")];
  expect(sessionOf(rows, undefined)).toEqual({
    chosen: newest,
    fresh: false,
    carry: false,
  });
  expect(sessionOf(rows, undefined, true).fresh).toBe(true);
  expect(sessionOf([open], undefined)).toEqual({
    chosen: undefined,
    fresh: true,
    carry: false,
  });
});

test("a person's choice of a session holds in the list that is read again", () => {
  const older = row("older");
  const rows = [row("newest"), older];
  expect(sessionOf(rows, own("older", false, true))).toEqual({
    chosen: older,
    fresh: false,
    carry: true,
  });
  // A new session stays a new one, and the plan's wish does not undo a choice.
  expect(sessionOf(rows, own("older", true)).fresh).toBe(true);
  expect(sessionOf(rows, own("older"), true).fresh).toBe(false);
  // Opened elsewhere meanwhile: its row says so.
  const live = row("older", { live: true });
  expect(sessionOf([row("newest"), live], own("older")).chosen).toBe(live);
});

test("a chosen session that the list no longer has gives no other one", () => {
  const none = { chosen: undefined, fresh: false, carry: false };
  const rows = [row("newest"), row("older", { account_id: "another" })];
  expect(sessionOf(rows, own("older", false, true))).toEqual(none);
  expect(sessionOf(rows, own("older"), true)).toEqual(none);
  expect(sessionOf([], own("older"))).toEqual(none);
  // Nothing of it is needed for a new session.
  expect(sessionOf(rows, own("older", true)).fresh).toBe(true);
});

test("only a list that was read says that a choice is gone", () => {
  const choice = { id: "a", name: "Work" };
  expect(goneChoice(choice, undefined)).toBeUndefined();
  expect(goneChoice(choice, [{ id: "a" }])).toBeUndefined();
  expect(goneChoice(choice, [{ id: "b" }])).toBe(choice);
  expect(goneChoice(undefined, [])).toBeUndefined();
});

test("a named account that the form does not offer any more stays named, with its reason", () => {
  const choice = { id: "night", name: "Night" };
  const listed = [
    { id: "main", client: "claude_code" },
    { id: "night", client: "codex" },
  ] as const;
  const plan = {
    known: true,
    clients: ["claude_code", "codex"],
    byPlan: true,
  } as const;
  const own = {
    known: true,
    clients: ["claude_code"],
    byPlan: false,
  } as const;
  expect(goneAccount(choice, listed, plan)).toBeUndefined();
  // The plan was switched off: the form is on its own client again.
  expect(goneAccount(choice, listed, own)).toEqual({
    ...choice,
    why: strings.handover.program.clientMismatch("Codex"),
  });
  // The plan still gives the client, and this one cannot be started any more.
  expect(
    goneAccount(choice, listed, { ...plan, clients: ["claude_code"] }),
  ).toEqual({ ...choice, why: strings.accounts.plan.clientUnavailable });
  expect(goneAccount(choice, [listed[0]], plan)).toEqual({
    ...choice,
    why: strings.accounts.plan.removed,
  });
  // Until the plan is read the field keeps the name and gives no reason.
  expect(goneAccount(choice, listed, { ...own, known: false })).toEqual(choice);
  expect(goneAccount(choice, undefined, own)).toBeUndefined();
  // The account of a hand-run agent, in a form that stands on another client.
  const given = { ...own, given: choice };
  expect(goneAccount(choice, listed, given)).toBeUndefined();
  expect(goneAccount({ ...choice }, listed, given)?.why).toBeDefined();
  expect(goneAccount(choice, [listed[0]], given)?.why).toBeDefined();
  expect(goneAccount(undefined, listed, own)).toBeUndefined();
});

test("the form for a hand-run agent keeps its choices for that agent only", () => {
  const draft = createHandDraft();
  const defaults = { client: "codex" } as const;
  const [language, setLanguage] = draft.form.language;
  const fill = () => {
    draft.adopt("one", defaults);
    setLanguage("en");
    flush();
  };
  fill();
  // The same terminal after a lost connection.
  draft.offer("one");
  flush();
  expect(draft.pending("one")).toEqual(defaults);
  expect(language()).toBe("en");

  draft.offer("two");
  flush();
  expect(draft.pending("one")).toBeUndefined();
  expect(language()).toBeUndefined();

  fill();
  expect(draft.pending("two")).toBeUndefined();
  draft.adopt("two", defaults);
  flush();
  expect(draft.pending("two")).toEqual(defaults);
  expect(language()).toBeUndefined();

  fill();
  draft.clear();
  flush();
  expect(draft.pending("one")).toBeUndefined();
  expect(language()).toBeUndefined();
});

test("a cleared draft is as a new one", () => {
  const draft = createStartDraft();
  const values = () =>
    Object.values(draft).map((field) =>
      typeof field === "function" ? null : field[0](),
    );
  const before = values();
  draft.local[1](true);
  draft.destination[1]({ address: "http://localhost:11434/v1", model: "work" });
  draft.opened[1](true);
  draft.client[1]({ client: "codex" });
  draft.planAsked[1](true);
  draft.managed[1](true);
  draft.account[1]({ id: "a", name: "Work" });
  draft.folder[1]({ id: "f", name: "/f" });
  draft.sandbox[1]("worktree");
  draft.language[1]("en");
  draft.permission[1]("full");
  draft.named[1]({ client: "codex", model: "m" });
  draft.session[1](own("older"));
  flush();
  expect(values().filter((value, at) => value === before[at])).toEqual([null]);
  draft.clear();
  flush();
  expect(values()).toEqual(before);
});

test("«Заменить агента» is open again with its fields for the same agent only", () => {
  const draft = createReplaceDraft();
  const start = (account: string) => () => ({
    client: "claude_code" as const,
    account,
    model: "",
    effort: "",
  });
  draft.open("terminals:role:1");
  draft.fields(start("a")).ownerNote[1]("Look at the export");
  draft.profile.language[1]("en");
  flush();
  // The header came back, and the account of the role has changed meanwhile.
  expect(draft.isOpen("terminals:role:1")).toBe(true);
  expect(draft.isOpen("overview:role:1")).toBe(false);
  expect(draft.isOpen("terminals:role:2")).toBe(false);
  const again = draft.fields(start("b"));
  expect(again.ownerNote[0]()).toBe("Look at the export");
  expect(again.account[0]()).toBe("a");
  expect(draft.profile.language[0]()).toBe("en");

  draft.close("terminals:role:1");
  expect(draft.isOpen("terminals:role:1")).toBe(false);
  draft.open("terminals:role:1");
  flush();
  const anew = draft.fields(start("b"));
  expect(anew.ownerNote[0]()).toBe("");
  expect(anew.account[0]()).toBe("b");
  expect(draft.profile.language[0]()).toBeUndefined();
});

test("another tab of «Терминалы» closes its «Заменить агента», not the one on «Обзор»", () => {
  const draft = createReplaceDraft();
  draft.open("terminals:role:1");
  draft.leaveTab();
  expect(draft.isOpen("terminals:role:1")).toBe(false);
  draft.open("overview:role:1");
  draft.leaveTab();
  expect(draft.isOpen("overview:role:1")).toBe(true);
});
