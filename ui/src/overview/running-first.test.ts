// ADE-698: the limits a project shows first are those of the accounts its
// agents run on now, by the core's own state of their tabs. The projects list
// and the project's card take the order from one rule.
import { describe, expect, test } from "vitest";
import type {
  Common_Terminal,
  Common_UsageLimitWindow,
} from "../ipc/wire.generated";
import type { LimitsAccount } from "../usage/usage-source";
import { limitNow } from "../waiting/project-summary";
import { worstFirst } from "./limit-rings";

const at = "2026-12-25T06:00:00.000Z";

const week = (used: number): Common_UsageLimitWindow => ({
  name: "week",
  class: "week",
  used_percent: used,
  reached: used === 100,
  resets_at: at,
  window_minutes: 10_080,
  state: "current",
  ends_at: at,
  ends_by: "reset",
});

type Relations = LimitsAccount["projects"][number]["relations"];

const project = "shop";

/** An account with so much of its week used; null where nothing was read. */
const account = (
  id: string,
  used: number | null,
  relations: Relations = ["allowed"],
  state: "fresh" | "stale" = "fresh",
): LimitsAccount => ({
  account_id: id,
  client: "claude_code",
  label: id,
  kind: "subscription",
  is_default: false,
  sign_in: "signed_in",
  reading:
    used === null
      ? { state: "none", why: "no_reading" }
      : {
          state,
          source: "claude_statusline",
          read_at: at,
          completeness: "complete",
          headline: null,
          windows: [week(used)],
        },
  projects: [{ project_id: project, name: project, relations }],
});

const used = { spent: 100, busy: 83, half: 50, calm: 37, unread: null };
type Id = keyof typeof used;

/** The project's accounts; roles run now on those of `on`. */
const accounts = (...on: Id[]) =>
  (Object.keys(used) as Id[]).map((id) =>
    account(id, used[id], on.includes(id) ? ["allowed", "bound"] : undefined),
  );

const order = (
  rows: LimitsAccount[],
  terminals: readonly Common_Terminal[] = [],
) =>
  worstFirst(rows, { projectId: project, terminals }).map(
    (item) => item.account_id,
  );
const asBefore = ["spent", "busy", "half", "calm", "unread"];

/** A session started by hand; its tab carries another account as well. */
const hand = (on?: string, state: Common_Terminal["state"] = "running") =>
  ({
    id: "hand",
    state,
    accounts: [
      { client: "claude_code", account_id: "busy", resolved_by: "project" },
    ],
    hand_session: { client: "claude_code", ...(on ? { account_id: on } : {}) },
  }) as unknown as Common_Terminal;

describe("the accounts agents run on now come first", () => {
  test("one running agent: its account, then the others as before", () => {
    expect(order(accounts("calm"))).toEqual([
      "calm",
      "spent",
      "busy",
      "half",
      "unread",
    ]);
  });

  test("two on different accounts: the one with less left", () => {
    expect(order(accounts("calm", "half"))).toEqual([
      "half",
      "calm",
      "spent",
      "busy",
      "unread",
    ]);
  });

  test("nobody runs: the one nearest a stop, as before", () => {
    expect(order(accounts())).toEqual(asBefore);
  });

  test("an account in a role's settings, or in use before, is not a running one", () => {
    const rows = accounts();
    rows[3] = account("calm", 37, ["allowed", "saved", "used"]);
    expect(order(rows)).toEqual(asBefore);
  });

  test("an agent of another project does not count", () => {
    const rows = accounts();
    rows[3]!.projects.push({
      project_id: "docs",
      name: "docs",
      relations: ["bound"],
    });
    expect(order(rows)).toEqual(asBefore);
  });

  test("a running account without a reading follows the running one with a number", () => {
    expect(order(accounts("unread"))[0]).toBe("unread");
    expect(order(accounts("unread", "calm")).slice(0, 3)).toEqual([
      "calm",
      "unread",
      "spent",
    ]);
  });

  test("a session started by hand counts by the account it was seen on", () => {
    expect(order(accounts(), [hand("calm")])[0]).toBe("calm");
    expect(order(accounts("calm"), [hand("half")]).slice(0, 3)).toEqual([
      "half",
      "calm",
      "spent",
    ]);
    for (const tab of [hand(), hand("calm", "exited"), hand("calm", "lost")])
      expect(order(accounts(), [tab])).toEqual(asBefore);
  });
});

describe("what the projects list says", () => {
  const of = { projectId: project };

  test("the running agent's account is named, whatever the others have left", () => {
    expect(limitNow(accounts("calm"), of)).toMatchObject({
      state: "known",
      account: { account_id: "calm" },
      window: { used_percent: 37 },
      others: 4,
      unknown: 1,
    });
    expect(limitNow(accounts(), of)).toMatchObject({
      account: { account_id: "spent" },
    });
  });

  test("a running account without a reading is unknown, not another's number", () => {
    expect(limitNow(accounts("unread"), of)).toMatchObject({
      state: "unknown",
      account: { account_id: "unread" },
      others: 4,
    });
  });

  test("an old number of the running agent's account is still old", () => {
    const old = account("old", 62, ["bound"], "stale");
    expect(limitNow([...accounts(), old], of)).toMatchObject({
      account: { account_id: "old" },
      stale: true,
    });
  });
});
