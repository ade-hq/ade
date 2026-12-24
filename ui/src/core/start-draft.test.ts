// ADE-670: what a start form keeps when its lists are read again.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import type { Terminals_PastSession } from "../ipc/wire.generated";
import { createStartDraft, goneChoice, sessionOf } from "./start-draft";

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

test("a cleared draft is as a new one", () => {
  const draft = createStartDraft();
  const values = () =>
    Object.values(draft).map((field) =>
      typeof field === "function" ? null : field[0](),
    );
  const before = values();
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
  draft.adopted[1]({ of: "t", defaults: { client: "codex" } });
  flush();
  expect(values().filter((value, at) => value === before[at])).toEqual([null]);
  draft.clear();
  flush();
  expect(values()).toEqual(before);
});
