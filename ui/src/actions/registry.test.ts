// ADE-281, the PM's test: every action of the registry is reachable from the
// palette, says why when it cannot run, and keeps its keys apart.
import { flush } from "solid-js";
import { afterAll, describe, expect, it } from "vitest";
import type { Common_Terminal } from "../ipc/wire.generated";
import {
  findRow,
  flatRows,
  nounActions,
  paletteGroups,
  type GroupId,
  type Group,
} from "../shell/palette/results";
import { settingText, settingsRegistry } from "../core/settings-registry";
import { language, setLanguage, strings } from "../strings";
import type {
  ActionContext,
  Found,
  FoundItem,
  PaletteEffects,
  Place,
} from "./context";
import { shortcutLabel } from "./keys";
import { parseRecent, recentKept, remember, type RecentItem } from "./recent";
import {
  actionEntry,
  actionRegistry,
  renamedActions,
  sameTarget,
  stateOn,
  type ActionEntry,
} from "./registry";
import type {
  ActionState,
  Platform,
  RoleActionId,
  Surface,
  Target,
} from "./types";

const at = "2026-12-17T05:00:00.000Z";
const everyGroup = new Set<GroupId>([
  "commands",
  "agents",
  "projects",
  "sections",
  "settings",
]);

/** A role's tab as the core publishes it; only the fields the palette reads. */
function roleTab(fields: {
  id: string;
  project: string;
  role: string;
  title: string;
  client: "claude_code" | "codex";
  state: Common_Terminal["state"];
}): Common_Terminal {
  return {
    id: fields.id,
    project_id: fields.project,
    title: fields.title,
    state: fields.state,
    generation: 2,
    accounts: [],
    agent: {
      role_id: fields.role,
      client: fields.client,
      session_mode: "new",
      model: null,
      effort: null,
      session: {
        client: fields.client,
        id: "session",
        bound_by: "launch",
        verification: "verified",
        resumable: true,
      },
      state: fields.state === "running" ? "running" : "ended",
      state_since: at,
      idle_confirmed_at: null,
      limit: null,
      last_error: null,
      usage: null,
      notes: [],
    },
  } as unknown as Common_Terminal;
}

interface Fixture {
  core: boolean;
  connected: boolean;
  place?: Partial<Place>;
  surface?: Surface;
  platform?: Platform;
  recent?: RecentItem[];
  busy?: boolean;
  header?: (roleId: string, id: RoleActionId) => ActionState | undefined;
  /** The core's answer for tasks and mail; `answer` with a core. */
  found?: Found;
  /** The tasks and messages «Недавние» keeps. */
  kept?: FoundItem[];
}

const tabs = (single: boolean) =>
  (single
    ? (["overview", "tasks", "terminals", "settings"] as const)
    : (["overview", "tasks", "agents", "terminals", "settings"] as const)
  ).map((id) => ({ id, title: strings.projectTabs.tabs[id] }));

/** A task the core found, or with `kind` a message. */
const item = (fields: Partial<FoundItem> & Pick<FoundItem, "id">) =>
  ({
    kind: "task",
    projectId: "lotos",
    title: "",
    detail: null,
    state: null,
    taskId: null,
    taskKey: null,
    roleId: null,
    ...fields,
  }) satisfies FoundItem;

/** The core's answer to «лот-41»: two tasks and two messages. */
const answer: Found = {
  query: "лот-41",
  status: "ready",
  items: [
    item({
      id: "t41",
      title: "Перенести настройки",
      detail: "ЛОТ-41",
      state: "open",
      taskKey: "ЛОТ-41",
    }),
    item({
      id: "t40",
      title: "Старая палитра",
      detail: "ЛОТ-40",
      state: "archived",
      taskKey: "ЛОТ-40",
    }),
    item({
      id: "m1",
      kind: "mail",
      title: "Готово к ревью",
      detail: "Лид",
      state: "note",
      taskId: "t41",
      taskKey: "ЛОТ-41",
      roleId: "lead",
    }),
    item({
      id: "m2",
      kind: "mail",
      title: "Вопрос по лотосу",
      state: "question",
      roleId: "lead",
    }),
  ],
};

/** The demo's shape on a core: a team, a single-agent project and the sandbox. */
function fixture(options: Fixture): {
  ctx: ActionContext;
  calls: string[];
} {
  const calls: string[] = [];
  const effects = new Proxy({} as PaletteEffects, {
    get:
      (_target, name) =>
      (...args: unknown[]) => {
        calls.push(`${String(name)} ${JSON.stringify(args)}`);
      },
  });
  const terminals = options.core
    ? [
        roleTab({
          id: "tab-lead",
          project: "lotos",
          role: "lead",
          title: "Лид",
          client: "claude_code",
          state: "running",
        }),
        roleTab({
          id: "tab-dev",
          project: "lotos",
          role: "dev",
          title: "Разработчик",
          client: "codex",
          state: "exited",
        }),
        roleTab({
          id: "tab-solo",
          project: "granit",
          role: "solo",
          title: "Агент Гранита",
          client: "claude_code",
          state: "running",
        }),
        roleTab({
          id: "tab-stand",
          project: "sandbox",
          role: "stand",
          title: "Стенд",
          client: "claude_code",
          state: "running",
        }),
      ]
    : [];
  const ctx: ActionContext = {
    surface: options.surface ?? "window",
    platform: options.platform ?? "other",
    core: options.core,
    connected: options.connected,
    sections: (["projects", "agents", "settings"] as const).map((id) => ({
      id,
      title: strings.shell.sections[id],
    })),
    pages: (["general", "accounts", "notifications"] as const).map((id) => ({
      id,
      title: strings.shell.settings.sections[id],
    })),
    settings: settingsRegistry.map((setting) => ({
      id: setting.id,
      label: settingText(setting.id, "label"),
      page: setting.scope === "app" ? setting.section : null,
      needsCore: setting.id === "start_at_login",
    })),
    projects: [
      {
        id: "lotos",
        name: "Лотос",
        sandbox: false,
        ok: true,
        single: false,
        tabs: tabs(false),
      },
      {
        id: "granit",
        name: "Гранит",
        sandbox: false,
        ok: true,
        single: true,
        tabs: tabs(true),
      },
      ...(options.core
        ? [
            {
              id: "sandbox",
              name: "Песочница",
              sandbox: true,
              ok: true,
              single: false,
              tabs: tabs(false),
            },
          ]
        : []),
    ],
    roles: options.core
      ? [
          ...terminals.map((terminal) => ({
            projectId: terminal.project_id ?? "",
            roleId: terminal.agent?.role_id ?? "",
            title: terminal.title,
            client: terminal.agent?.client ?? null,
            state: terminal.state,
            terminal,
            ...(terminal.project_id === "sandbox"
              ? { sandbox: true as const }
              : {}),
          })),
          {
            projectId: "lotos",
            roleId: "review",
            title: "Ревьюер",
            client: "codex",
            state: strings.team.roster.live.waiting,
            waiting: true,
          },
        ]
      : [
          {
            projectId: "lotos",
            roleId: "demo-lead",
            title: "Лид",
            client: "claude_code",
            state: "работает",
            demo: true,
          },
        ],
    terminals: options.core
      ? [
          { projectId: "lotos", id: "shell", title: "bash", state: "running" },
          { projectId: "lotos", id: "ended", title: "zsh", state: "exited" },
        ]
      : [],
    place: {
      section: "projects",
      projectId: null,
      tab: null,
      roleId: null,
      terminalId: null,
      ...options.place,
    },
    newProject: {
      label: strings.shell.palette.actions.newProject,
      ready: true,
    },
    sandbox: options.core ? { exists: true } : null,
    notices: options.core ? 1 : null,
    busy: () => options.busy === true,
    launch: () => ({ kind: "ready" }),
    roleHeader: (roleId, id) => options.header?.(roleId, id),
    roleSet: (roleId) => roleId === "lead",
    recent: options.recent ?? [],
    found:
      options.found ??
      (options.core ? answer : { query: "", status: "off", items: [] }),
    kept: options.kept ?? [],
    do: effects,
  };
  return { ctx, calls };
}

/** The noun whose actions hold a target: its agent, else its project. */
function nounOf(target: Target): Target | undefined {
  if (target.kind === "role") return target;
  if (
    target.kind === "project" ||
    target.kind === "tab" ||
    target.kind === "client" ||
    target.kind === "terminal"
  )
    return { kind: "project", projectId: target.projectId };
  return undefined;
}

function search(ctx: ActionContext, query: string): Group[] {
  return paletteGroups(ctx, query, "all", { kind: "search" }, everyGroup);
}

/**
 * Typed by its palette label: the row itself, or its command's step, or the
 * actions of its agent or project found by name.
 */
function reach(
  ctx: ActionContext,
  entry: ActionEntry,
  target: Target,
): string | undefined {
  const label = entry.paletteLabel(target, ctx);
  const found = search(ctx, label);
  if (findRow(found, entry.id, target)) return "row";
  const step = flatRows(found).find(
    (row) => row.kind === "step" && row.id === entry.id && row.label === label,
  );
  if (
    step &&
    findRow(
      paletteGroups(ctx, "", "all", { kind: "step", id: entry.id, label }),
      entry.id,
      target,
    )
  )
    return "step";
  const noun = nounOf(target);
  if (!noun) return undefined;
  const nounEntry = actionEntry(
    noun.kind === "role" ? "role.open" : "project.open",
  );
  if (!nounEntry) return undefined;
  const name = nounEntry.paletteLabel(noun, ctx);
  const named = search(ctx, name);
  if (!findRow(named, nounEntry.id, noun)) return undefined;
  return nounActions(ctx, noun).some(
    (row) =>
      row.id === entry.id &&
      row.target !== undefined &&
      sameTarget(row.target, target),
  )
    ? "actions"
    : undefined;
}

const previous = language();
afterAll(() => {
  setLanguage(previous);
  flush();
});

const places: readonly [string, Partial<Place>][] = [
  ["nothing open", {}],
  ["a team project", { projectId: "lotos", tab: "overview" }],
  ["an agent", { projectId: "lotos", tab: "terminals", roleId: "lead" }],
  ["a terminal", { projectId: "lotos", tab: "terminals", terminalId: "shell" }],
  ["a single-agent project", { projectId: "granit", roleId: "solo" }],
  ["the sandbox", { projectId: "sandbox", tab: "terminals", roleId: "stand" }],
];

describe.each(["ru", "en"] as const)("the registry in %s", (lang) => {
  const use = () => {
    setLanguage(lang);
    flush();
  };

  it.each([true, false])(
    "reaches every target of every entry from the palette (core: %s)",
    (core) => {
      use();
      const missing: string[] = [];
      const covered = new Set<string>();
      for (const [where, place] of places) {
        const { ctx } = fixture({ core, connected: true, place });
        for (const entry of actionRegistry)
          for (const target of entry.targets(ctx)) {
            covered.add(entry.id);
            if (!reach(ctx, entry, target))
              missing.push(`${entry.id} ${JSON.stringify(target)} (${where})`);
          }
      }
      expect(missing).toEqual([]);
      if (core)
        expect(
          actionRegistry
            .map((entry) => entry.id)
            .filter((id) => !covered.has(id)),
        ).toEqual([]);
    },
  );

  it("offers each target's actions in its place, in «Здесь» or its actions", () => {
    use();
    const missing: string[] = [];
    for (const entry of actionRegistry) {
      if (entry.noun) continue;
      const { ctx: plain } = fixture({ core: true, connected: true });
      for (const target of entry.targets(plain)) {
        const noun = nounOf(target);
        if (!noun || !("projectId" in noun)) continue;
        const { ctx } = fixture({
          core: true,
          connected: true,
          place: {
            projectId: noun.projectId,
            roleId: noun.kind === "role" ? noun.roleId : null,
          },
        });
        const here = paletteGroups(ctx, "", "all", { kind: "search" });
        if (
          !findRow(here, entry.id, target) &&
          !nounActions(ctx, noun).some(
            (row) =>
              row.id === entry.id &&
              row.target !== undefined &&
              sameTarget(row.target, target),
          )
        )
          missing.push(`${entry.id} ${JSON.stringify(target)}`);
      }
    }
    expect(missing).toEqual([]);
  });

  it.each([
    [true, true],
    [true, false],
    [false, true],
  ])(
    "says why whenever an entry cannot run (core: %s, connected: %s)",
    (core, connected) => {
      use();
      for (const surface of ["window", "browser", "phone"] as const)
        for (const busy of [false, true])
          for (const [, place] of places) {
            const { ctx } = fixture({ core, connected, place, surface, busy });
            for (const entry of actionRegistry)
              for (const target of entry.targets(ctx)) {
                const state = stateOn(entry, ctx, target);
                if (state.kind !== "ready")
                  expect(
                    state.reason.trim(),
                    `${entry.id} ${JSON.stringify(target)}`,
                  ).not.toBe("");
                if (state.kind === "unavailable" && state.fix) {
                  const fix = actionEntry(state.fix.id);
                  expect(
                    fix,
                    `${entry.id} fixes with ${state.fix.id}`,
                  ).toBeDefined();
                }
                expect(
                  entry.paletteLabel(target, ctx).trim(),
                  `${entry.id} ${JSON.stringify(target)}`,
                ).not.toBe("");
              }
          }
    },
  );
});

describe("the registry's ids and keys", () => {
  it("are unique, and a renamed id leads to a current one", () => {
    const ids = actionRegistry.map((entry) => entry.id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const [old, current] of Object.entries(renamedActions)) {
      expect(ids).not.toContain(old);
      expect(ids).toContain(current);
    }
  });

  it("give each binding to one entry, and take no Ctrl+letter but Ctrl+K", () => {
    const { ctx } = fixture({
      core: true,
      connected: true,
      place: { projectId: "lotos" },
    });
    const owners = new Map<string, Set<string>>();
    for (const entry of actionRegistry)
      for (const target of entry.targets(ctx)) {
        const shortcut = entry.shortcut?.(target);
        if (!shortcut) continue;
        const set = owners.get(shortcut) ?? new Set<string>();
        set.add(entry.id);
        owners.set(shortcut, set);
      }
    for (const [shortcut, ids] of owners)
      expect([...ids], shortcut).toHaveLength(1);
    for (const platform of ["other", "mac"] as const)
      for (const shortcut of ["palette", "settings", "newTerminal"] as const) {
        const label = shortcutLabel(shortcut, platform);
        if (platform === "other" && /^Ctrl\+[A-Z]$/.test(label))
          expect(label).toBe("Ctrl+K");
      }
  });
});

describe("the palette's lists", () => {
  it("put commands first for a verb and agents first for a name (PM c)", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({ core: true, connected: true });
    expect(search(ctx, "запуст")[0]?.id).toBe("commands");
    const named = search(ctx, "Лид");
    expect(named[0]?.id).toBe("agents");
    expect(named[0]?.rows[0]?.label).toBe("Лид");
    // The best match's own actions follow it.
    expect(named[1]?.id).toBe("nounActions");
    expect(named[1]?.rows.map((row) => row.id)).toContain("role.stop");
  });

  it("show the current agent's main actions with an empty query", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({
      core: true,
      connected: true,
      place: { projectId: "lotos", roleId: "lead" },
    });
    const here = paletteGroups(ctx, "", "all", { kind: "search" }).find(
      (group) => group.id === "here",
    );
    expect(here?.rows.map((row) => row.id)).toEqual([
      "role.dialogue",
      "role.stop",
      "role.restart",
      "role.changeModel",
      "role.changeAccount",
    ]);
  });

  it("keep one «Сменить аккаунт…» per agent, any time it is not busy (PM b)", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({ core: true, connected: true });
    const lead = { kind: "role", projectId: "lotos", roleId: "lead" } as const;
    const labels = nounActions(ctx, lead).map((row) => row.label);
    expect(labels.filter((label) => label === "Сменить аккаунт…")).toHaveLength(
      1,
    );
    const entry = actionEntry("role.changeAccount");
    expect(entry && stateOn(entry, ctx, lead).kind).toBe("ready");
    const { ctx: busy } = fixture({ core: true, connected: true, busy: true });
    expect(entry && stateOn(entry, busy, lead)).toEqual({
      kind: "busy",
      reason: strings.terminal.role.busy,
    });
  });

  it("list a disabled action with its reason instead of hiding it", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({
      core: true,
      connected: true,
      place: { projectId: "lotos", roleId: "lead" },
    });
    const start = findRow(search(ctx, "Запустить агента"), "role.start", {
      kind: "role",
      projectId: "lotos",
      roleId: "lead",
    });
    expect(start?.state).toEqual({
      kind: "unavailable",
      reason: strings.actions.reasons.running,
    });
  });

  it("offer the way out of a disabled row where there is one", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({ core: true, connected: true });
    const entry = actionEntry("project.sandbox");
    const state = entry && stateOn(entry, ctx, { kind: "app" });
    expect(state).toEqual({
      kind: "unavailable",
      reason: strings.actions.reasons.sandboxExists,
      fix: {
        id: "project.open",
        target: { kind: "project", projectId: "sandbox" },
      },
    });
  });

  it("take the header's answer while it is on screen", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({
      core: true,
      connected: true,
      header: (roleId, id) =>
        roleId === "lead" && id === "role.resume"
          ? { kind: "unavailable", reason: "Сессия ещё не записана." }
          : undefined,
    });
    const entry = actionEntry("role.resume");
    const lead = { kind: "role", projectId: "lotos", roleId: "lead" } as const;
    expect(entry && stateOn(entry, ctx, lead)).toEqual({
      kind: "unavailable",
      reason: "Сессия ещё не записана.",
    });
  });

  it("send the phone's computer actions to the computer, and say so", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({ core: true, connected: true, surface: "phone" });
    const entry = actionEntry("role.stop");
    const state =
      entry &&
      stateOn(entry, ctx, { kind: "role", projectId: "lotos", roleId: "lead" });
    expect(state?.kind).toBe("ready");
    expect(state?.kind === "ready" && state.detail).toContain(
      strings.actions.onComputer,
    );
  });

  it("run the chosen action through the app's effects", () => {
    const { ctx, calls } = fixture({ core: true, connected: true });
    const entry = actionEntry("role.stop");
    entry?.run(ctx, { kind: "role", projectId: "lotos", roleId: "lead" });
    expect(calls).toEqual(['roleAction ["lotos","lead","role.stop"]']);
  });
});

describe("«Недавние»", () => {
  it("keep the newest first, once each, up to the limit", () => {
    const item = (projectId: string, time: number): RecentItem => ({
      id: "project.open",
      target: { kind: "project", projectId },
      at: time,
    });
    let list: RecentItem[] = [];
    for (let index = 0; index < recentKept + 5; index += 1)
      list = remember(list, item(`p${index}`, index));
    list = remember(list, item("p10", 100));
    expect(list).toHaveLength(recentKept);
    expect(list[0]).toEqual(item("p10", 100));
    expect(
      list.filter(
        (each) =>
          each.target.kind === "project" && each.target.projectId === "p10",
      ),
    ).toHaveLength(1);
  });

  it("ignore what storage holds that is not an item", () => {
    expect(parseRecent({})).toEqual([]);
    expect(
      parseRecent([
        {
          id: "project.open",
          target: { kind: "project", projectId: "a" },
          at: 1,
        },
        { id: "project.open", target: { kind: 1 }, at: 1 },
        { id: 1, target: { kind: "app" }, at: 1 },
        "text",
      ]),
    ).toEqual([
      {
        id: "project.open",
        target: { kind: "project", projectId: "a" },
        at: 1,
      },
    ]);
  });

  it("draw only items whose target is still there", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({
      core: true,
      connected: true,
      recent: [
        {
          id: "project.open",
          target: { kind: "project", projectId: "gone" },
          at: 2,
        },
        {
          id: "project.open",
          target: { kind: "project", projectId: "lotos" },
          at: 1,
        },
      ],
    });
    const recent = paletteGroups(ctx, "", "all", { kind: "search" }).find(
      (group) => group.id === "recent",
    );
    expect(recent?.rows.map((row) => row.label)).toEqual(["Лотос"]);
  });
});

describe("tasks and mail from the core (card B)", () => {
  it("reach every task and message the core found", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({ core: true, connected: true, found: answer });
    const missing: string[] = [];
    for (const id of ["task.open", "mail.open"] as const) {
      const entry = actionEntry(id);
      const targets = entry?.targets(ctx) ?? [];
      expect(targets).toHaveLength(2);
      for (const target of targets)
        if (entry && reach(ctx, entry, target) !== "row")
          missing.push(`${id} ${JSON.stringify(target)}`);
    }
    expect(missing).toEqual([]);
  });

  it("put a task whose key is the query first and open it by its key", () => {
    setLanguage("ru");
    flush();
    const { ctx, calls } = fixture({
      core: true,
      connected: true,
      found: answer,
    });
    const groups = search(ctx, "лот-41");
    expect(groups[0]?.id).toBe("tasks");
    const first = groups[0]?.rows[0];
    expect(first?.label).toBe("Перенести настройки");
    expect(first?.state).toEqual({ kind: "ready", detail: "ЛОТ-41 · открыта" });
    expect(
      findRow(groups, "task.open", {
        kind: "task",
        projectId: "lotos",
        taskId: "t40",
      })?.state,
    ).toEqual({ kind: "ready", detail: "ЛОТ-40 · в архиве" });
    expect(
      findRow(groups, "mail.open", {
        kind: "mail",
        projectId: "lotos",
        mailId: "m1",
      })?.state,
    ).toEqual({ kind: "ready", detail: "Сообщение · Лид" });

    actionEntry("task.open")?.run(ctx, {
      kind: "task",
      projectId: "lotos",
      taskId: "t41",
    });
    actionEntry("mail.open")?.run(ctx, {
      kind: "mail",
      projectId: "lotos",
      mailId: "m2",
    });
    expect(calls).toEqual([
      'openTask ["lotos","ЛОТ-41"]',
      `openMail [${JSON.stringify(answer.items[3])}]`,
    ]);
  });

  it("say why the core's tasks and mail are missing", () => {
    setLanguage("ru");
    flush();
    const reasons = {
      offline: strings.actions.reasons.foundOffline,
      unsupported: strings.actions.reasons.foundUnsupported,
      failed: strings.actions.reasons.foundFailed,
    } as const;
    for (const [status, reason] of Object.entries(reasons)) {
      const { ctx } = fixture({
        core: true,
        connected: true,
        found: { query: "лот", status: status as Found["status"], items: [] },
      });
      const note = search(ctx, "лот").find((group) => group.id === "found");
      expect(note?.rows.map((row) => [row.kind, row.state])).toEqual([
        ["note", { kind: "unavailable", reason }],
      ]);
    }
    const { ctx } = fixture({
      core: true,
      connected: true,
      found: { query: "лот", status: "waiting", items: [] },
    });
    expect(search(ctx, "лот").some((group) => group.id === "found")).toBe(
      false,
    );
  });

  it("ask to narrow the query when the core read the newest only", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({
      core: true,
      connected: true,
      found: { ...answer, more: true },
    });
    const groups = search(ctx, "лот-41");
    const note = groups.find((group) => group.id === "found");
    expect(note?.rows.map((row) => [row.kind, row.label, row.state])).toEqual([
      [
        "note",
        strings.actions.labels.foundMore,
        { kind: "ready", detail: strings.actions.reasons.foundMore },
      ],
    ]);
    expect(groups.at(-1)?.id).toBe("found");
  });

  it("put an agent the core found by its key first", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({
      core: true,
      connected: true,
      found: {
        query: "lead",
        status: "ready",
        items: [
          item({
            id: "lead",
            kind: "role",
            title: "Лид",
            detail: "lead",
            state: "running",
          }),
        ],
      },
    });
    const groups = search(ctx, "lead");
    expect(groups[0]?.id).toBe("agents");
    expect(groups[0]?.rows[0]?.target).toEqual({
      kind: "role",
      projectId: "lotos",
      roleId: "lead",
    });
  });

  it("keep an opened task and message in «Недавние» without the query", () => {
    setLanguage("ru");
    flush();
    const task = answer.items[0]!;
    const mail = answer.items[2]!;
    const list = [
      {
        id: "mail.open" as const,
        target: { kind: "mail" as const, projectId: "lotos", mailId: "m1" },
        at: 2,
        item: mail,
      },
      {
        id: "task.open" as const,
        target: { kind: "task" as const, projectId: "lotos", taskId: "t41" },
        at: 1,
        item: task,
      },
    ];
    expect(parseRecent(JSON.parse(JSON.stringify(list)))).toEqual(list);
    const { ctx, calls } = fixture({
      core: true,
      connected: true,
      found: { query: "", status: "idle", items: [] },
      recent: list,
      kept: [mail, task],
    });
    const recent = paletteGroups(ctx, "", "all", { kind: "search" }).find(
      (group) => group.id === "recent",
    );
    expect(recent?.rows.map((row) => row.label)).toEqual([
      "Готово к ревью",
      "Перенести настройки",
    ]);
    actionEntry("task.open")?.run(ctx, list[1]!.target);
    expect(calls).toEqual(['openTask ["lotos","ЛОТ-41"]']);
  });

  it("drop a kept task and message whose project is gone", () => {
    setLanguage("ru");
    flush();
    const task = { ...answer.items[0]!, projectId: "gone" };
    const mail = answer.items[2]!;
    const { ctx } = fixture({
      core: true,
      connected: true,
      found: { query: "", status: "idle", items: [] },
      recent: [
        {
          id: "task.open",
          target: { kind: "task", projectId: "gone", taskId: "t41" },
          at: 2,
          item: task,
        },
        {
          id: "mail.open",
          target: { kind: "mail", projectId: "lotos", mailId: "m1" },
          at: 1,
          item: mail,
        },
      ],
      kept: [task, mail],
    });
    const recent = paletteGroups(ctx, "", "all", { kind: "search" }).find(
      (group) => group.id === "recent",
    );
    expect(recent?.rows.map((row) => row.label)).toEqual(["Готово к ревью"]);
    expect(actionEntry("task.open")?.targets(ctx)).toEqual([]);
  });
});
