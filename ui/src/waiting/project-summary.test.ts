// «Сейчас в проектах»: who is counted as standing or working, whom a line
// names, in which order the projects stand, and what is said of their limits
// when a part of them is not known.
import { describe, expect, test } from "vitest";
import { quotaRemaining } from "../i18n/quota";
import { catalogs } from "../strings";
import type { Project } from "../data/projects-source";
import type {
  Common_TaskSummary,
  Common_Terminal,
  Common_UsageLimitWindow,
} from "../ipc/wire.generated";
import type { LimitsAccount } from "../usage/usage-source";
import {
  inOrder,
  limitNow,
  projectAccounts,
  projectNow,
  type ProjectNow,
} from "./project-summary";

const at = (minute: number) =>
  `2026-12-23T06:${String(minute).padStart(2, "0")}:00.000Z`;

const project = (id: string) => ({ id, key: id, name: id }) as Project;

type AgentState = NonNullable<Common_Terminal["agent"]>["state"];

let position = 0;
/** A role's tab; the role has the tab's own name. */
const tab = (
  id: string,
  state: AgentState,
  fields: Partial<Common_Terminal> = {},
  agent: Partial<NonNullable<Common_Terminal["agent"]>> = {},
) =>
  ({
    id,
    title: id,
    state: "running",
    position: position++,
    agent: {
      role_id: id,
      client: "claude_code",
      state,
      state_since: at(30),
      notes: [],
      session: { verification: "verified" },
      ...agent,
    },
    ...fields,
  }) as unknown as Common_Terminal;

const waits = (
  reason: NonNullable<Common_Terminal["waits"]>["reason"],
  minute = 0,
) => ({ waits: { id: `${reason}:1`, reason, since: at(minute) } });

/** A session the owner started in a terminal, or a plain terminal. */
const hand = (id: string, client?: "codex") =>
  ({
    id,
    title: "fish",
    state: "running",
    position: position++,
    ...(client ? { hand_session: { client } } : {}),
  }) as unknown as Common_Terminal;

const task = (
  key: string,
  role: string | null,
  fields: Partial<Common_TaskSummary> = {},
) =>
  ({
    id: key,
    key,
    title: `Title of ${key}`,
    state: "open",
    holder: role && { holder: { kind: "role", role_id: role } },
    ...fields,
  }) as unknown as Common_TaskSummary;

const read = (
  rows: Common_TaskSummary[],
  state: "ready" | "loading" | "failed" = "ready",
) => ({ rows, state });

const now = (
  terminals: Common_Terminal[],
  tasks?: ReturnType<typeof read>,
  id = "shop",
) => projectNow(project(id), terminals, tasks);

const said = (row: ProjectNow | null) =>
  row && {
    stands: row.stands && [
      row.stands.count,
      row.stands.agent.terminal.id,
      row.stands.agent.why,
    ],
    works: row.works && [
      row.works.count,
      row.works.agent.terminal.id,
      row.works.task && "task" in row.works.task
        ? row.works.task.task.key
        : (row.works.task?.state ?? null),
    ],
    rests: row.rests && [
      row.rests.idle,
      row.rests.agent.terminal.id,
      row.rests.agent.state,
    ],
  };

describe("what an agent does", () => {
  test("an agent that waits for the owner stands, with the card's own word", () => {
    for (const reason of [
      "permission",
      "question",
      "hooks_question",
      "limit",
      "move_blocked",
      "start_unconfirmed",
      "resumed_idle",
      "limit_reset",
    ] as const)
      expect(said(now([tab("dev", "running", waits(reason))]))?.stands).toEqual(
        [1, "dev", reason],
      );
  });

  test("a move that a hold refused says so, and that the hold is over", () => {
    const held = (until?: string) =>
      tab("dev", "at_limit", {
        ...waits("move_blocked"),
        account_move_blocked: {
          skipped: [{ reason: "account_held", ...(until ? { until } : {}) }],
        },
      } as Partial<Common_Terminal>);
    expect(said(now([held(at(59))]))?.stands?.[2]).toBe("account_held");
    expect(said(now([held()]))?.stands?.[2]).toBe("hold_ended");
  });

  test("an agent at a limit and a lost tab stand without the owner", () => {
    const row = now([tab("dev", "at_limit")]);
    expect(said(row)?.stands).toEqual([1, "dev", "at_limit"]);
    expect(row?.stands?.agent.needsOwner).toBe(false);
    expect(
      said(now([tab("dev", "running", { state: "lost" })]))?.stands,
    ).toEqual([1, "dev", "lost"]);
  });

  test("a role that ended stands while it holds an open task, else it is gone", () => {
    const ended = tab("dev", "ended", { state: "exited" });
    expect(said(now([ended], read([task("A-1", "dev")])))?.stands).toEqual([
      1,
      "dev",
      "stopped",
    ]);
    const closed = task("A-1", "dev", { state: "closed" });
    for (const rows of [[], [task("A-1", "lead")], [closed]])
      expect(now([ended], read(rows))).toBeNull();
    // An agent that asked and then went still waits for its answer.
    const asked = tab("dev", "ended", {
      state: "exited",
      ...waits("limit_reset"),
    });
    expect(said(now([asked]))?.stands?.[2]).toBe("limit_reset");
  });

  test("a session started by hand is an agent that never counts as working", () => {
    expect(said(now([hand("tab", "codex")]))).toEqual({
      stands: null,
      works: null,
      rests: [0, "tab", "standalone"],
    });
    expect(now([hand("tab")])).toBeNull();
    expect(now([tab("dev", "running", { state: "closed" })])).toBeNull();
  });

  test("a Codex role that waits for its first message is not called free", () => {
    const fresh = tab(
      "dev",
      "unknown",
      {},
      { client: "codex", session: { verification: "pending" } as never },
    );
    expect(said(now([fresh]))?.rests).toEqual([0, "dev", "first_message"]);
  });
});

describe("what a project's lines say", () => {
  test("the owner's own wait is named first, then who stands the longest", () => {
    const row = now([
      tab("limited", "at_limit", {}, { state_since: at(1) }),
      tab("later", "running", waits("question", 20)),
      tab("sooner", "running", waits("permission", 10)),
      tab("lead", "running"),
    ]);
    expect(said(row)?.stands).toEqual([3, "sooner", "permission"]);
    expect(said(row)?.works?.slice(0, 2)).toEqual([1, "lead"]);
  });

  test("the first working agent with a task is named, in the order of tabs", () => {
    const agents = [
      tab("pm", "running"),
      tab("lead", "starting"),
      tab("dev", "running"),
    ];
    const tasks = read([
      task("A-3", "dev"),
      task("A-2", "lead"),
      task("A-1", "lead"),
    ]);
    // Of several tasks, the first of the list, as in «Агенты».
    expect(said(now(agents, tasks))?.works).toEqual([3, "lead", "A-2"]);
    expect(said(now([...agents].reverse(), tasks))?.works?.[1]).toBe("lead");
  });

  test("without a task to name, the line says why", () => {
    const agents = [tab("lead", "running"), tab("dev", "running")];
    const works = (tasks?: ReturnType<typeof read>) =>
      said(now(agents, tasks))?.works;
    expect(works(read([]))).toEqual([2, "lead", "none"]);
    expect(works(read([], "loading"))).toEqual([2, "lead", "loading"]);
    // The rows known before the refusal may name an old holder.
    expect(works(read([task("A-1", "dev")], "failed"))).toEqual([
      2,
      "lead",
      "failed",
    ]);
    // The project or the core keeps no tasks.
    expect(works()).toEqual([2, "lead", null]);
  });

  test("the free ones are counted only while nobody works", () => {
    const free = [tab("a", "waiting_input"), tab("b", "waiting_input")];
    expect(said(now(free))?.rests).toEqual([2, "a", "waiting_input"]);
    expect(said(now([...free, tab("c", "running")]))?.rests).toBeNull();
    expect(
      said(now([...free, tab("c", "running", waits("question"))])),
    ).toEqual({
      stands: [1, "c", "question"],
      works: null,
      rests: [2, "a", "waiting_input"],
    });
    expect(said(now([tab("x", "unknown"), ...free]))?.rests?.[1]).toBe("a");
  });

  test("one agent is alone, also in a team; a second tab makes two", () => {
    expect(now([tab("dev", "running")])?.alone).toBe(true);
    expect(now([tab("dev", "running"), hand("shell")])?.alone).toBe(true);
    expect(now([tab("dev", "running"), hand("tab", "codex")])?.alone).toBe(
      false,
    );
  });
});

test("the projects go by who needs the owner, then who stands, then by name", () => {
  const rows = [
    now([tab("a", "running")], undefined, "atlas"),
    now([tab("b", "running", waits("question", 20))], undefined, "bot"),
    now([tab("c", "at_limit")], undefined, "crm"),
    now([tab("d", "waiting_input")], undefined, "docs"),
    now([tab("e", "running", waits("permission", 5))], undefined, "edge"),
    now([tab("f", "running", { state: "lost" })], undefined, "forge"),
  ].flatMap((row) => row ?? []);
  expect(inOrder(rows).map((row) => row.project.id)).toEqual([
    "edge",
    "bot",
    "crm",
    "forge",
    "atlas",
    "docs",
  ]);
});

const window = (
  name: "five_hour" | "week",
  percent: number | null,
  fields: Partial<Common_UsageLimitWindow> = {},
): Common_UsageLimitWindow => ({
  name,
  class: name,
  used_percent: percent,
  reached: false,
  resets_at: at(59),
  window_minutes: 300,
  state: "current",
  ends_at: at(59),
  ends_by: "reset",
  ...fields,
});

const account = (
  id: string,
  windows: Common_UsageLimitWindow[] | null,
  fields: Partial<LimitsAccount> = {},
  state: "fresh" | "stale" = "fresh",
): LimitsAccount => ({
  account_id: id,
  client: "codex",
  label: id,
  kind: "subscription",
  is_default: false,
  sign_in: "signed_in",
  reading: windows
    ? {
        state,
        source: "codex_app_server",
        read_at: at(0),
        completeness: "complete",
        headline: null,
        windows,
      }
    : { state: "none", why: "no_reading" },
  projects: [],
  ...fields,
});

describe("what is said of the limits", () => {
  test("the account and the window nearest a stop are named", () => {
    const calm = account("calm", [window("five_hour", 10), window("week", 40)]);
    const busy = account("busy", [window("five_hour", 20), window("week", 72)]);
    expect(limitNow([calm, busy])).toMatchObject({
      state: "known",
      account: { account_id: "busy" },
      window: { name: "week", used_percent: 72 },
      stale: false,
      others: 1,
      unknown: 0,
    });
    const spent = account("spent", [
      window("five_hour", 100, { reached: true }),
      window("week", 72),
    ]);
    expect(limitNow([busy, spent])).toMatchObject({
      account: { account_id: "spent" },
      window: { name: "five_hour", reached: true },
    });
  });

  test("an unknown limit is unknown, and never a number", () => {
    const unread = account("unread", null);
    const noPercent = account("no-percent", [window("five_hour", null)]);
    const reset = account("reset", [
      window("five_hour", 95, { state: "reset" }),
    ]);
    for (const one of [unread, noPercent, reset])
      expect(limitNow([one])).toEqual({
        state: "unknown",
        account: one,
        others: 0,
      });
    const known = account("known", [window("week", 28)], {}, "stale");
    expect(limitNow([unread, known, reset])).toMatchObject({
      state: "known",
      account: { account_id: "known" },
      stale: true,
      others: 2,
      unknown: 2,
    });
    expect(limitNow([])).toEqual({ state: "none" });
  });

  test("a project's accounts are those its own card shows", () => {
    const of = (...ids: string[]) =>
      ids.map((id) => ({ project_id: id, name: id, relations: [] }));
    // The answer for «shop»: a place there exactly where it is related.
    const accounts = [
      account("own", null, { place: "allowed", projects: of("shop") }),
      account("both", null, { place: "used", projects: of("docs", "shop") }),
      account("theirs", null, { place: "other", projects: of("docs") }),
      account("spare", null, { place: "other" }),
    ];
    const ids = (rows: LimitsAccount[]) => rows.map((row) => row.account_id);
    expect(ids(projectAccounts(accounts, "shop"))).toEqual(
      ids(accounts.filter(({ place }) => place !== "other")),
    );
    expect(ids(projectAccounts(accounts, "docs"))).toEqual(["both", "theirs"]);
  });

  test("rounds the summary down without rounding a positive remainder to zero", () => {
    const shown = (used: number) =>
      catalogs.en.quota.amount(quotaRemaining(used), "short");
    expect([0, 28.5, 71.5, 99, 100, 104].map(shown)).toEqual([
      "100%",
      "71%",
      "28%",
      "1%",
      null,
      null,
    ]);
    expect(shown(99.6)).toBe("< 1%");
  });
});
