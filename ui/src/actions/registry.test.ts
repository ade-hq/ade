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
  ProjectRunItem,
} from "./context";
import { shortcutLabel } from "./keys";
import { parseRecent, recentKept, remember, type RecentItem } from "./recent";
import {
  actionEntry,
  actionRegistry,
  newTerminalHere,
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
  managed?: boolean;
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
      notes: fields.managed ? ["managed_dialogue"] : [],
    },
  } as unknown as Common_Terminal;
}

interface Fixture {
  core: boolean;
  stoppedClaude?: boolean;
  connected: boolean;
  place?: Partial<Place>;
  surface?: Surface;
  platform?: Platform;
  recent?: RecentItem[];
  busy?: boolean;
  header?: (roleId: string, id: RoleActionId) => ActionState | undefined;
  /** The core offers «Запустить» (ADE-269); on a core by default. */
  runsOffered?: boolean;
  /** Each project's «Запустить», over the fixture's own. */
  runs?: Record<string, ProjectRunItem | "reading" | "unknown">;
  /** The window opens folders in an editor (ADE-268); in a window by default. */
  editor?: boolean;
  /** The core's answer for tasks and mail; `answer` with a core. */
  found?: Found;
  /** The tasks and messages «Недавние» keeps. */
  kept?: FoundItem[];
}

/** Bound and not yet confirmed, nothing bound, and a run going. */
const fixtureRuns: Record<string, ProjectRunItem> = {
  lotos: {
    label: "Сборка",
    revision: "r-lotos",
    live: false,
    runId: null,
    confirmed: false,
    busy: false,
  },
  granit: {
    label: null,
    revision: null,
    live: false,
    runId: null,
    confirmed: false,
    busy: false,
  },
  sandbox: {
    label: "Стенд",
    revision: "r-sandbox",
    live: true,
    runId: "run-stand",
    confirmed: true,
    busy: false,
  },
};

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
  if (options.core && options.stoppedClaude) {
    terminals.push(
      roleTab({
        id: "tab-writer",
        project: "lotos",
        role: "writer",
        title: "Автор",
        client: "claude_code",
        state: "exited",
      }),
      roleTab({
        id: "tab-editor",
        project: "lotos",
        role: "editor",
        title: "Редактор",
        client: "claude_code",
        state: "exited",
        managed: true,
      }),
    );
  }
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
            // The single agent has a transferable session at its limit.
            ...(terminal.agent?.role_id === "solo"
              ? { canMoveSession: true as const }
              : {}),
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
    projectRuns: options.runsOffered ?? options.core,
    editor: options.editor ?? (options.surface ?? "window") === "window",
    projectRun: (projectId) =>
      options.runs?.[projectId] ?? fixtureRuns[projectId] ?? "unknown",
    busy: () => options.busy === true,
    launch: () => ({ kind: "ready" }),
    roleHeader: (roleId, id) => options.header?.(roleId, id),
    roleSet: (roleId) => roleId === "lead",
    roleForms: (roleId) => ({
      compaction: roleId === "lead" || roleId === "stand",
      recovery: ["lead", "dev", "stand"].includes(roleId),
    }),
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
  // A step of its own label lists every target (review B26).
  const stepLabel = entry.stepLabel?.() ?? label;
  const step = flatRows(found).find(
    (row) =>
      row.kind === "step" && row.id === entry.id && row.label === stepLabel,
  );
  if (
    step &&
    findRow(
      paletteGroups(ctx, "", "all", {
        kind: "step",
        id: entry.id,
        label: stepLabel,
      }),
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
        const { ctx } = fixture({
          core,
          connected: true,
          place,
          stoppedClaude: true,
        });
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

  it("finds English role titles by their former Russian names in both palette scopes", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({ core: true, connected: true });
    const titles = { lead: "Lead", review: "Reviewer" } as const;
    const withEnglishTitles: ActionContext = {
      ...ctx,
      roles: ctx.roles.map((role) =>
        role.roleId === "lead" || role.roleId === "review"
          ? { ...role, title: titles[role.roleId] }
          : role,
      ),
    };
    for (const [query, label, roleId] of [
      ["лид", "Lead", "lead"],
      ["ревьюер", "Reviewer", "review"],
    ] as const) {
      for (const scope of ["all", "agents"] as const) {
        for (const name of [query, label]) {
          const group = paletteGroups(withEnglishTitles, name, scope, {
            kind: "search",
          }).find((group) => group.id === "agents");
          expect(group?.rows).toEqual(
            expect.arrayContaining([
              expect.objectContaining({
                id: "role.open",
                label,
                target: { kind: "role", projectId: "lotos", roleId },
              }),
            ]),
          );
        }
      }
    }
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
      "role.replace",
    ]);
  });

  it("offers one replacement for the agent and finds it by either name away from a limit", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({
      core: true,
      connected: true,
      place: { projectId: "lotos", roleId: "lead" },
    });
    const lead = { kind: "role", projectId: "lotos", roleId: "lead" } as const;
    const labels = nounActions(ctx, lead).map((row) => row.label);
    expect(
      labels.filter(
        (label) => label === "Заменить агента, модель или аккаунт…",
      ),
    ).toHaveLength(1);
    expect(
      labels.filter((label) => label === "Перенести сессию на другой аккаунт…"),
    ).toHaveLength(0);
    for (const query of ["заменить агента", "сменить аккаунт"]) {
      const rows = paletteGroups(ctx, query, "commands", { kind: "search" })
        .flatMap(({ rows }) => rows)
        .filter(
          ({ id }) => id === "role.replace" || id === "role.changeAccount",
        );
      expect(rows.map(({ label }) => label)).toEqual([
        "Заменить агента, модель или аккаунт…",
      ]);
    }
    const entry = actionEntry("role.replace");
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

  it("open «⋯»'s compaction and recovery forms on its rules (review B17)", () => {
    setLanguage("ru");
    flush();
    const { ctx, calls } = fixture({
      core: true,
      connected: true,
      place: { projectId: "lotos", tab: "terminals", roleId: "lead" },
    });
    const roles = (id: "role.compaction" | "role.recovery") =>
      actionEntry(id)
        ?.targets(ctx)
        .map((target) => (target.kind === "role" ? target.roleId : ""));
    // The sandbox's stand-in has no settings of its own.
    expect(roles("role.compaction")).toEqual(["lead"]);
    expect(roles("role.recovery")).toEqual(["lead", "dev"]);
    const lead = { kind: "role", projectId: "lotos", roleId: "lead" } as const;
    for (const [id, label] of [
      ["role.compaction", strings.control.role.compactionSettings],
      ["role.recovery", strings.control.recovery.menu],
    ] as const) {
      expect(findRow(search(ctx, label), id, lead)?.state.kind).toBe("ready");
      actionEntry(id)?.run(ctx, lead);
    }
    expect(calls).toEqual([
      'roleAction ["lotos","lead","role.compaction"]',
      'roleAction ["lotos","lead","role.recovery"]',
    ]);
  });

  it.each(["ru", "en"] as const)(
    "name a working agent's same-session restart as «⋯» does (review B18, %s)",
    (lang) => {
      setLanguage(lang);
      flush();
      const { ctx } = fixture({ core: true, connected: true });
      const entry = actionEntry("role.resume")!;
      const lead = {
        kind: "role",
        projectId: "lotos",
        roleId: "lead",
      } as const;
      const dev = { kind: "role", projectId: "lotos", roleId: "dev" } as const;
      // The lead and Granit's agent work; the developer has stopped.
      const restart = strings.terminal.role.restartSession;
      const resume = strings.actions.labels.roleResume;
      expect(entry.paletteLabel(lead, ctx)).toBe(restart);
      expect(entry.paletteLabel(dev, ctx)).toBe(resume);
      // Each name is a step of its own that lists its agents.
      const step = (query: string, label: string) =>
        flatRows(search(ctx, query)).some(
          (row) =>
            row.kind === "step" && row.id === entry.id && row.label === label,
        );
      const listed = (label: string) =>
        flatRows(
          paletteGroups(ctx, "", "all", { kind: "step", id: entry.id, label }),
        ).map((row) => (row.target?.kind === "role" ? row.target.roleId : ""));
      expect(step(restart, restart)).toBe(true);
      expect(listed(restart)).toEqual(["lead", "solo"]);
      expect(step(resume, resume)).toBe(true);
      expect(listed(resume)).toEqual(["dev"]);
      // The restart's words find it, as the new session's do theirs.
      for (const word of strings.actions.keywords.sameSession)
        expect(step(word, restart)).toBe(true);
      const placed = fixture({
        core: true,
        connected: true,
        place: { projectId: "lotos", tab: "terminals", roleId: "lead" },
      }).ctx;
      expect(findRow(search(placed, restart), entry.id, lead)).toBeDefined();
    },
  );
});

describe("the palette's names, icons and notes (ADE-281)", () => {
  it("names a project or an agent once in its own row (point 2)", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({
      core: true,
      connected: true,
      recent: [
        {
          id: "role.open",
          target: { kind: "role", projectId: "lotos", roleId: "lead" },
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
    expect(recent?.rows.map((row) => [row.label, row.chip])).toEqual([
      ["Лид", "Лотос"],
      ["Лотос", ""],
    ]);
    // An action on them still names its target.
    const { ctx: placed } = fixture({
      core: true,
      connected: true,
      place: { projectId: "lotos", roleId: "lead" },
    });
    const stop = findRow(search(placed, "Остановить"), "role.stop", {
      kind: "role",
      projectId: "lotos",
      roleId: "lead",
    });
    expect(stop?.chip).toBe("Лид · Лотос");
  });

  it("says an empty «Недавние» as a note, not a warning (point 3)", () => {
    setLanguage("ru");
    flush();
    const entry = actionEntry("palette.clearRecent")!;
    const { ctx: empty } = fixture({ core: true, connected: true });
    expect(stateOn(entry, empty, { kind: "app" })).toEqual({
      kind: "unavailable",
      reason: strings.actions.reasons.noRecent,
      quiet: true,
    });
    // Other reasons stay warnings.
    const start = actionEntry("role.start")!;
    const running = stateOn(start, empty, {
      kind: "role",
      projectId: "lotos",
      roleId: "lead",
    });
    expect(running.kind).toBe("unavailable");
    expect(running).not.toHaveProperty("quiet");
  });

  it.each(["ru", "en"] as const)(
    "tells the project's settings from the app's (point 5, %s)",
    (lang) => {
      setLanguage(lang);
      flush();
      const { ctx } = fixture({
        core: true,
        connected: true,
        place: { projectId: "lotos" },
      });
      const rows = flatRows(search(ctx, strings.projectTabs.tabs.settings));
      const project = rows.find(
        (row) =>
          row.id === "project.tab" &&
          row.target?.kind === "tab" &&
          row.target.projectId === "lotos",
      );
      expect(project?.label).toBe(strings.actions.labels.projectSettings);
      expect(project?.chip).toBe("Лотос");
      const app = rows.find(
        (row) =>
          row.id === "nav.section" &&
          row.target?.kind === "section" &&
          row.target.section === "settings",
      );
      expect(app?.label).not.toBe(project?.label);
      // Its other tabs keep their own names.
      const tasks = findRow(
        search(ctx, strings.projectTabs.tabs.tasks),
        "project.tab",
        { kind: "tab", projectId: "lotos", tab: "tasks" },
      );
      expect(tasks?.label).toBe(strings.projectTabs.tabs.tasks);
    },
  );
});

describe("the project's «Запустить» (ADE-269, review B22)", () => {
  const run = actionEntry("project.run")!;
  const lotos = { kind: "project", projectId: "lotos" } as const;
  const granit = { kind: "project", projectId: "granit" } as const;
  const sandbox = { kind: "project", projectId: "sandbox" } as const;

  it.each(["ru", "en"] as const)(
    "reads as its button: bound, unbound and running (%s)",
    (lang) => {
      setLanguage(lang);
      flush();
      const text = strings.actions;
      const { ctx } = fixture({ core: true, connected: true });
      expect(run.paletteLabel(lotos, ctx)).toBe(
        text.labels.projectRunBound("Сборка"),
      );
      // Not confirmed yet: the header asks first, and the row says so.
      expect(stateOn(run, ctx, lotos)).toEqual({
        kind: "ready",
        detail: text.details.runAsks,
      });
      // Nothing bound: what to do, and the way to the project's settings.
      expect(run.paletteLabel(granit, ctx)).toBe(text.labels.projectRun);
      expect(stateOn(run, ctx, granit)).toEqual({
        kind: "unavailable",
        reason: text.reasons.runUnbound,
        fix: {
          id: "project.tab",
          target: { kind: "tab", projectId: "granit", tab: "settings" },
        },
      });
      // A run going: the button stops it.
      expect(run.paletteLabel(sandbox, ctx)).toBe(
        text.labels.projectRunStop("Стенд"),
      );
      expect(stateOn(run, ctx, sandbox)).toEqual({
        kind: "ready",
        detail: text.details.runLive,
      });
    },
  );

  it("waits for the core's answer and for the button's own request", () => {
    setLanguage("ru");
    flush();
    const text = strings.actions;
    const { ctx } = fixture({
      core: true,
      connected: true,
      runs: {
        lotos: "reading",
        granit: {
          label: "Тесты",
          revision: "r-granit",
          live: false,
          runId: null,
          confirmed: true,
          busy: true,
        },
        sandbox: {
          label: "Стенд",
          revision: "r-sandbox",
          live: false,
          runId: null,
          confirmed: true,
          busy: false,
        },
      },
    });
    expect(run.paletteLabel(lotos, ctx)).toBe(text.labels.projectRun);
    expect(stateOn(run, ctx, lotos)).toEqual({
      kind: "busy",
      reason: text.reasons.checkingRun,
    });
    expect(stateOn(run, ctx, granit)).toEqual({
      kind: "busy",
      reason: strings.terminal.role.busy,
    });
    // Confirmed: it runs at once.
    expect(stateOn(run, ctx, sandbox)).toEqual({ kind: "ready" });
    const { ctx: offline } = fixture({ core: true, connected: false });
    expect(stateOn(run, offline, lotos).kind).toBe("unavailable");
  });

  it("is absent where the core runs no bound command", () => {
    const { ctx } = fixture({
      core: true,
      connected: true,
      runsOffered: false,
    });
    expect(run.targets(ctx)).toEqual([]);
    const { ctx: demo } = fixture({ core: false, connected: true });
    expect(run.targets(demo)).toEqual([]);
  });

  it("follows «Новый терминал» in a project's «Здесь» and is found by the command's name", () => {
    setLanguage("ru");
    flush();
    const { ctx } = fixture({
      core: true,
      connected: true,
      place: { projectId: "lotos", tab: "overview" },
    });
    const here = paletteGroups(ctx, "", "all", { kind: "search" }).find(
      (group) => group.id === "here",
    );
    const ids = here?.rows.map((row) => row.id) ?? [];
    expect(ids.indexOf("project.run")).toBe(ids.indexOf("terminal.new") + 1);
    expect(findRow(search(ctx, "сборка"), "project.run", lotos)).toBeDefined();
    // Elsewhere, one «Запустить» step lists the projects, and the command's
    // name finds it (review B26).
    const { ctx: away } = fixture({ core: true, connected: true });
    const steps = (query: string) =>
      flatRows(search(away, query)).filter(
        (row) => row.kind === "step" && row.id === "project.run",
      );
    expect(steps("сборка").map((row) => row.label)).toEqual([
      strings.actions.labels.projectRun,
    ]);
    expect(steps("запустить")).toHaveLength(1);
  });

  it("keeps every project in its open step while the core answers (review B26)", () => {
    setLanguage("ru");
    flush();
    const runs: Record<string, ProjectRunItem | "reading"> = {
      lotos: "reading",
      granit: "reading",
      sandbox: "reading",
    };
    const { ctx } = fixture({ core: true, connected: true, runs });
    const step = flatRows(search(ctx, "запустить")).find(
      (row) => row.kind === "step" && row.id === "project.run",
    );
    expect(step?.label).toBe(strings.actions.labels.projectRun);
    const view = {
      kind: "step",
      id: "project.run",
      label: step?.label ?? "",
    } as const;
    const listed = () =>
      flatRows(paletteGroups(ctx, "", "all", view)).map((row) => [
        row.target,
        row.label,
      ]);
    expect(listed()).toHaveLength(3);
    // The answers come while the list stays open.
    Object.assign(runs, fixtureRuns);
    expect(listed()).toEqual([
      [lotos, strings.actions.labels.projectRunBound("Сборка")],
      [granit, strings.actions.labels.projectRun],
      [sandbox, strings.actions.labels.projectRunStop("Стенд")],
    ]);
  });

  it("presses the project's button with what its row offered (reviews B25, B28)", () => {
    const { ctx, calls } = fixture({ core: true, connected: true });
    run.run(ctx, lotos);
    run.run(ctx, sandbox);
    const { ctx: unanswered, calls: more } = fixture({
      core: true,
      connected: true,
      runs: { lotos: "unknown" },
    });
    run.run(unanswered, lotos);
    expect([...calls, ...more]).toEqual([
      'runProject ["lotos",{"kind":"start","revision":"r-lotos"}]',
      // The run it showed, by its id: a run started since is not it.
      'runProject ["sandbox",{"kind":"stop","runId":"run-stand"}]',
      'runProject ["lotos",{"kind":"start","revision":null}]',
    ]);
  });
});

describe("the project's «Открыть в IDE» (ADE-268)", () => {
  const entry = actionEntry("project.openInEditor")!;
  const lotos = { kind: "project", projectId: "lotos" } as const;

  it.each(["ru", "en"] as const)(
    "opens in the window and says why elsewhere (%s)",
    (lang) => {
      setLanguage(lang);
      flush();
      const text = strings.actions;
      for (const core of [true, false]) {
        const { ctx } = fixture({ core, connected: true });
        expect(entry.paletteLabel(lotos, ctx)).toBe(
          strings.shell.header.openIde,
        );
        expect(stateOn(entry, ctx, lotos)).toEqual({ kind: "ready" });
      }
      // The phone and a browser show the row, and that it opens only on
      // the computer.
      for (const surface of ["phone", "browser"] as const) {
        const { ctx } = fixture({ core: true, connected: true, surface });
        expect(entry.targets(ctx)).toContainEqual(lotos);
        expect(stateOn(entry, ctx, lotos)).toEqual({
          kind: "unavailable",
          reason: text.reasons.computerOnly,
        });
      }
      const { ctx: old } = fixture({
        core: true,
        connected: true,
        editor: false,
      });
      expect(stateOn(entry, old, lotos)).toEqual({
        kind: "unavailable",
        reason: text.reasons.editorUnsupported,
      });
    },
  );

  it("follows «Запустить» in a project's «Здесь» and is found as an editor", () => {
    setLanguage("ru");
    flush();
    const { ctx, calls } = fixture({
      core: true,
      connected: true,
      place: { projectId: "lotos", tab: "overview" },
    });
    const here = paletteGroups(ctx, "", "all", { kind: "search" }).find(
      (group) => group.id === "here",
    );
    const ids = here?.rows.map((row) => row.id) ?? [];
    expect(ids.indexOf("project.openInEditor")).toBe(
      ids.indexOf("project.run") + 1,
    );
    expect(
      findRow(search(ctx, "редактор"), "project.openInEditor", lotos),
    ).toBeDefined();
    entry.run(ctx, lotos);
    expect(calls).toEqual(['openInEditor ["lotos"]']);
  });

  it.each(["projects", "settings"])(
    "lists the projects in its step from «%s», each with its state (review B29)",
    (section) => {
      setLanguage("ru");
      flush();
      const text = strings.actions;
      const place = { section };
      const steps = (ctx: ActionContext, query: string) =>
        flatRows(search(ctx, query)).filter(
          (row) => row.kind === "step" && row.id === "project.openInEditor",
        );
      const listed = (ctx: ActionContext) =>
        flatRows(
          paletteGroups(ctx, "", "all", {
            kind: "step",
            id: "project.openInEditor",
            label: strings.shell.header.openIde,
          }),
        );
      const { ctx, calls } = fixture({ core: true, connected: true, place });
      expect(steps(ctx, "IDE").map((row) => row.label)).toEqual([
        strings.shell.header.openIde,
      ]);
      expect(steps(ctx, "редактор")).toHaveLength(1);
      expect(listed(ctx).map((row) => row.target)).toEqual(
        ctx.projects.map((project) => ({
          kind: "project",
          projectId: project.id,
        })),
      );
      const chosen = listed(ctx).find((row) =>
        sameTarget(row.target ?? { kind: "app" }, lotos),
      );
      expect(chosen?.state).toEqual({ kind: "ready" });
      entry.run(ctx, lotos);
      expect(calls).toEqual(['openInEditor ["lotos"]']);
      // The phone lists them too, each saying it opens on the computer.
      const { ctx: phone } = fixture({
        core: true,
        connected: true,
        place,
        surface: "phone",
      });
      expect(steps(phone, "IDE")).toHaveLength(1);
      expect(listed(phone).map((row) => row.state)).toEqual(
        phone.projects.map(() => ({
          kind: "unavailable",
          reason: text.reasons.computerOnly,
        })),
      );
      const { ctx: old } = fixture({
        core: true,
        connected: true,
        place,
        editor: false,
      });
      expect(listed(old).map((row) => row.state)).toEqual(
        old.projects.map(() => ({
          kind: "unavailable",
          reason: text.reasons.editorUnsupported,
        })),
      );
    },
  );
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

// ADE-618: the keys and the macOS menu's «New Terminal» ask the same rule.
describe("⌘T on the page", () => {
  const open = { core: true, connected: true, place: { projectId: "lotos" } };

  it("opens a terminal in the open project", () => {
    const { ctx, calls } = fixture(open);
    newTerminalHere(ctx)?.();
    expect(calls).toEqual(['newTerminal ["lotos"]']);
  });

  it("does nothing without an open project", () => {
    const { ctx } = fixture({ ...open, place: { projectId: null } });
    expect(newTerminalHere(ctx)).toBeUndefined();
  });

  it("does nothing where no terminal can be opened", () => {
    const cases: Record<string, Fixture> = {
      "the core is not reached": { ...open, connected: false },
      "another operation waits": { ...open, busy: true },
      "the sandbox": { ...open, place: { projectId: "sandbox" } },
      "a project that left the list": { ...open, place: { projectId: "gone" } },
      "the demo has no core": { ...open, core: false },
    };
    for (const [name, options] of Object.entries(cases))
      expect(newTerminalHere(fixture(options).ctx), name).toBeUndefined();
    const { ctx } = fixture(open);
    const lost = ctx.projects.map((each) => ({ ...each, ok: false }));
    expect(
      newTerminalHere({ ...ctx, projects: lost }),
      "the project's folder is gone",
    ).toBeUndefined();
  });
});

describe("«Добавить существующий проект» (ADE-549)", () => {
  it("opens the wizard on a folder that exists, found by what the folder is", () => {
    setLanguage("ru");
    flush();
    const { ctx, calls } = fixture({ core: true, connected: true });
    for (const query of ["Добавить существ", "репозиторий"])
      expect(
        flatRows(search(ctx, query)).map((row) => row.id),
        query,
      ).toContain("project.addExisting");
    actionEntry("project.addExisting")?.run(ctx, { kind: "app" });
    expect(calls).toEqual(['newProject ["existing"]']);
  });

  it("stands once where «Новый проект» adds nothing but such a folder", () => {
    const { ctx } = fixture({ core: true, connected: true });
    const entry = actionEntry("project.addExisting");
    expect(entry?.targets(ctx)).toEqual([{ kind: "app" }]);
    ctx.newProject = {
      label: strings.core.newProject.title,
      ready: true,
      foldersOnly: true,
    };
    expect(entry?.targets(ctx)).toEqual([]);
    expect(actionEntry("project.new")?.targets(ctx)).toEqual([{ kind: "app" }]);
    ctx.newProject = null;
    expect(entry?.targets(ctx)).toEqual([]);
  });
});
