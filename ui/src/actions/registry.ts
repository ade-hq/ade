// ADE-281: the action registry. Each entry names what it acts on, says
// whether it can run now and why not, and runs through the context, so the
// palette and the registry test read the same entries. Ids are stable and
// never reused.
import type { ClientIconId } from "../clients/marks";
import { replacementLabel } from "../core/handover";
import { dialogueModeLabel, dialogueModes } from "../dialogue/mode-switch";
import { strings } from "../strings";
import { agentPrograms, agents } from "../terminal/agents";
import type {
  ActionContext,
  FoundItem,
  ProjectRunItem,
  RoleItem,
  RunIntent,
} from "./context";
import {
  resumeReason,
  roleBusyReason,
  stopReason,
  type RoleFacts,
} from "./reasons/role";
import type {
  ActionId,
  ActionState,
  EntryGroup,
  Reach,
  RoleActionId,
  ShortcutId,
  Surface,
  Target,
  TargetKind,
  TargetOf,
} from "./types";

const text = strings.actions;

export interface ActionEntry<K extends TargetKind = TargetKind> {
  id: ActionId;
  group: EntryGroup;
  target: K;
  /** A row that names a thing: opening it is the action, → shows its actions. */
  noun?: true;
  /**
   * Without its target on screen the palette offers the entry once and then
   * a step that lists the targets.
   */
  step?: true;
  /**
   * The step's one label where each target's own label follows its state,
   * so the step and its list stay while the states load (review B26); the
   * targets' labels still find the step.
   */
  stepLabel?(): string;
  /** In context, as a button says it. */
  label(target: TargetOf<K>, ctx: ActionContext): string;
  /** Out of context, as the palette and a global menu say it. */
  paletteLabel(target: TargetOf<K>, ctx: ActionContext): string;
  keywords?(): readonly string[];
  /** `run` acts at once; `open` lands on the control or its confirmation. */
  effect: "run" | "open";
  /** Every target the entry applies to now. */
  targets(ctx: ActionContext): TargetOf<K>[];
  state(ctx: ActionContext, target: TargetOf<K>): ActionState;
  run(ctx: ActionContext, target: TargetOf<K>): void;
  surfaces: Readonly<Record<Surface, Reach>>;
  shortcut?(target: TargetOf<K>): ShortcutId | undefined;
  /** The client whose mark goes before the label. */
  client?(target: TargetOf<K>, ctx: ActionContext): ClientIconId | null;
  /** The core operations it sends (card C checks them against the UI's). */
  ops: readonly string[];
}

const everywhere = { window: "here", browser: "here", phone: "here" } as const;
/** It runs on the computer, whatever shows it. */
const computer = {
  window: "here",
  browser: "computer",
  phone: "computer",
} as const;

const ready = (detail?: string): ActionState =>
  detail ? { kind: "ready", detail } : { kind: "ready" };
const unavailable = (reason: string): ActionState => ({
  kind: "unavailable",
  reason,
});

function projectOf(ctx: ActionContext, id: string) {
  return ctx.projects.find((project) => project.id === id);
}

/** What «Недавние» keeps of a project that is still in the list (review B8). */
function kept(ctx: ActionContext): readonly FoundItem[] {
  return ctx.kept.filter((item) => projectOf(ctx, item.projectId));
}

/**
 * A task, a message or an agent the core found for the current query, else
 * a task or a message «Недавние» keeps. The core's answer is the newer one.
 */
export function foundOf(
  ctx: ActionContext,
  kind: FoundItem["kind"],
  id: string,
): FoundItem | undefined {
  const named = (item: FoundItem) => item.kind === kind && item.id === id;
  return ctx.found.items.find(named) ?? kept(ctx).find(named);
}

/** The found tasks or messages, then those «Недавние» keeps and the search did not give. */
function foundItems(
  ctx: ActionContext,
  kind: "task" | "mail",
): readonly FoundItem[] {
  const found = ctx.found.items.filter((item) => item.kind === kind);
  const ids = new Set(found.map((item) => item.id));
  return [
    ...found,
    ...kept(ctx).filter((item) => item.kind === kind && !ids.has(item.id)),
  ];
}

export function roleOf(ctx: ActionContext, id: string): RoleItem | undefined {
  return ctx.roles.find((role) => role.roleId === id);
}

/** What the palette knows of a role tab without its header on screen. */
function roleFacts(ctx: ActionContext, role: RoleItem): RoleFacts | undefined {
  if (!role.terminal) return undefined;
  return {
    terminal: role.terminal,
    connected: ctx.connected,
    busy: ctx.busy(role.projectId),
    handingOver: role.handingOver === true,
  };
}

/** A reason that only waits for an operation is `busy`; the rest is `unavailable`. */
function fromReason(facts: RoleFacts, reason: string | undefined): ActionState {
  if (reason === undefined) return ready();
  return facts.connected && reason === roleBusyReason(facts)
    ? { kind: "busy", reason }
    : unavailable(reason);
}

/** The header's answer when it is mounted, else the palette's own. */
function roleState(
  ctx: ActionContext,
  target: TargetOf<"role">,
  id: RoleActionId,
  own: (facts: RoleFacts) => ActionState,
): ActionState {
  const header = ctx.roleHeader(target.roleId, id);
  if (header) return header;
  const role = roleOf(ctx, target.roleId);
  const facts = role && roleFacts(ctx, role);
  if (!facts) return ctx.connected ? ready() : unavailable(disconnected());
  return own(facts);
}

const disconnected = () => strings.handover.disconnected;

/** The roles that have a tab, filtered. */
function tabRoles(
  ctx: ActionContext,
  keep: (role: RoleItem) => boolean = () => true,
): TargetOf<"role">[] {
  return ctx.roles
    .filter((role) => role.terminal && keep(role))
    .map((role) => ({
      kind: "role",
      projectId: role.projectId,
      roleId: role.roleId,
    }));
}

function roleTitle(target: TargetOf<"role">, ctx: ActionContext) {
  return roleOf(ctx, target.roleId)?.title ?? "";
}

/** One role action that the header runs, with its labels and state. */
function roleEntry(entry: {
  id: RoleActionId;
  label: (target: TargetOf<"role">, ctx: ActionContext) => string;
  stepLabel?: () => string;
  keywords?: () => readonly string[];
  effect: "run" | "open";
  keep?: (role: RoleItem, ctx: ActionContext) => boolean;
  own: (facts: RoleFacts, role: RoleItem) => ActionState;
  ops: readonly string[];
  surfaces?: Readonly<Record<Surface, Reach>>;
}) {
  return {
    id: entry.id,
    group: "agent",
    target: "role",
    step: true,
    stepLabel: entry.stepLabel,
    label: entry.label,
    paletteLabel: entry.label,
    keywords: entry.keywords,
    effect: entry.effect,
    targets: (ctx) =>
      tabRoles(ctx, (role) => (entry.keep ? entry.keep(role, ctx) : true)),
    state: (ctx, target) =>
      roleState(ctx, target, entry.id, (facts) => {
        const role = roleOf(ctx, target.roleId);
        return role ? entry.own(facts, role) : ready();
      }),
    run: (ctx, target) =>
      ctx.do.roleAction(target.projectId, target.roleId, entry.id),
    surfaces: entry.surfaces ?? everywhere,
    client: (target, ctx) => roleOf(ctx, target.roleId)?.client ?? null,
    ops: entry.ops,
  } satisfies ActionEntry<"role">;
}

const busyOnly = (facts: RoleFacts) => fromReason(facts, roleBusyReason(facts));

const stoppedDialogueModes = (role: RoleItem) =>
  !role.sandbox &&
  role.terminal?.state !== "running" &&
  dialogueModes(role.terminal).length > 0;

function launchLabel(program: keyof typeof agents): string {
  return strings.shell.palette.actions[agents[program].command];
}

/** «Запустить» as its button reads: the bound command, or the stop of its run. */
function runLabel(target: TargetOf<"project">, ctx: ActionContext): string {
  const run = ctx.projectRun(target.projectId);
  if (run === "reading" || run === "unknown") return text.labels.projectRun;
  if (run.live)
    return run.label === null
      ? strings.projectRun.stop
      : text.labels.projectRunStop(run.label);
  return run.label === null
    ? text.labels.projectRun
    : text.labels.projectRunBound(run.label);
}

/** What a «Запустить» row offers, for the header to check (reviews B25, B28). */
function runIntent(run: ProjectRunItem | "reading" | "unknown"): RunIntent {
  if (run === "reading" || run === "unknown")
    return { kind: "start", revision: null };
  return run.live
    ? { kind: "stop", runId: run.runId }
    : { kind: "start", revision: run.revision };
}

export const actionRegistry: readonly ActionEntry[] = [
  {
    id: "nav.section",
    group: "navigation",
    target: "section",
    label: (target, ctx) =>
      ctx.sections.find((section) => section.id === target.section)?.title ??
      target.section,
    paletteLabel: (target, ctx) =>
      ctx.sections.find((section) => section.id === target.section)?.title ??
      target.section,
    effect: "run",
    targets: (ctx) =>
      ctx.sections.map((section) => ({
        kind: "section",
        section: section.id,
      })),
    state: () => ready(),
    run: (ctx, target) => ctx.do.openSection(target.section),
    surfaces: everywhere,
    shortcut: (target) =>
      target.section === "settings" ? "settings" : undefined,
    ops: [],
  } satisfies ActionEntry<"section">,
  {
    id: "nav.settingsPage",
    group: "settings",
    target: "page",
    label: (target, ctx) =>
      ctx.pages.find((page) => page.id === target.page)?.title ?? target.page,
    paletteLabel: (target, ctx) =>
      text.labels.settingsPage(
        ctx.pages.find((page) => page.id === target.page)?.title ?? target.page,
      ),
    keywords: () => text.keywords.settings,
    effect: "run",
    targets: (ctx) =>
      ctx.pages.map((page) => ({ kind: "page", page: page.id })),
    state: () => ready(text.details.page),
    run: (ctx, target) => ctx.do.openPage(target.page),
    surfaces: everywhere,
    ops: [],
  } satisfies ActionEntry<"page">,
  {
    id: "nav.setting",
    group: "settings",
    target: "setting",
    label: (target, ctx) =>
      ctx.settings.find((setting) => setting.id === target.setting)?.label ??
      target.setting,
    paletteLabel: (target, ctx) =>
      ctx.settings.find((setting) => setting.id === target.setting)?.label ??
      target.setting,
    effect: "open",
    targets: (ctx) =>
      ctx.settings.flatMap((setting): TargetOf<"setting">[] => {
        if (setting.page !== null)
          return [{ kind: "setting", setting: setting.id }];
        const project = ctx.place.projectId;
        return project
          ? [{ kind: "setting", setting: setting.id, projectId: project }]
          : [];
      }),
    state: (ctx, target) => {
      const setting = ctx.settings.find((each) => each.id === target.setting);
      if (setting?.needsCore && !ctx.core)
        return unavailable(strings.shell.settings.needsCore);
      if (target.projectId)
        return ready(
          text.details.projectSetting(
            projectOf(ctx, target.projectId)?.name ?? "",
          ),
        );
      const page = ctx.pages.find((each) => each.id === setting?.page);
      return ready(page ? text.details.setting(page.title) : undefined);
    },
    run: (ctx, target) => ctx.do.openSetting(target.setting, target.projectId),
    surfaces: everywhere,
    ops: [],
  } satisfies ActionEntry<"setting">,
  {
    id: "project.open",
    group: "project",
    target: "project",
    noun: true,
    label: (target, ctx) => projectOf(ctx, target.projectId)?.name ?? "",
    paletteLabel: (target, ctx) => projectOf(ctx, target.projectId)?.name ?? "",
    keywords: () => text.keywords.project,
    effect: "run",
    targets: (ctx) =>
      ctx.projects.map((project) => ({
        kind: "project",
        projectId: project.id,
      })),
    state: () => ready(text.details.project),
    run: (ctx, target) => ctx.do.openProject(target.projectId),
    surfaces: everywhere,
    ops: [],
  } satisfies ActionEntry<"project">,
  {
    id: "project.tab",
    group: "navigation",
    target: "tab",
    label: (target, ctx) =>
      projectOf(ctx, target.projectId)?.tabs.find(
        (tab) => tab.id === target.tab,
      )?.title ?? target.tab,
    // Beside the app's «Настройки», the project's are named as such.
    paletteLabel: (target, ctx) =>
      target.tab === "settings"
        ? text.labels.projectSettings
        : (projectOf(ctx, target.projectId)?.tabs.find(
            (tab) => tab.id === target.tab,
          )?.title ?? target.tab),
    effect: "run",
    targets: (ctx) =>
      ctx.projects.flatMap((project) =>
        project.tabs.map((tab) => ({
          kind: "tab" as const,
          projectId: project.id,
          tab: tab.id,
        })),
      ),
    state: () => ready(),
    run: (ctx, target) => ctx.do.openProject(target.projectId, target.tab),
    surfaces: everywhere,
    ops: [],
  } satisfies ActionEntry<"tab">,
  {
    id: "project.new",
    group: "app",
    target: "app",
    label: (_target, ctx) =>
      ctx.newProject?.label ?? strings.shell.palette.actions.newProject,
    paletteLabel: (_target, ctx) =>
      ctx.newProject?.label ?? strings.shell.palette.actions.newProject,
    keywords: () => text.keywords.projectNew,
    effect: "open",
    targets: (ctx) => (ctx.newProject ? [{ kind: "app" }] : []),
    state: (ctx) =>
      ctx.newProject?.ready ? ready() : unavailable(disconnected()),
    run: (ctx) => ctx.do.newProject(),
    surfaces: everywhere,
    ops: ["project.create", "project.register"],
  } satisfies ActionEntry<"app">,
  {
    id: "project.addExisting",
    group: "app",
    target: "app",
    label: () => strings.shell.palette.actions.existingProject,
    paletteLabel: () => strings.shell.palette.actions.existingProject,
    keywords: () => text.keywords.projectExisting,
    effect: "open",
    // «Новый проект» of a core without the wizard is the same action.
    targets: (ctx) =>
      ctx.newProject && !ctx.newProject.foldersOnly ? [{ kind: "app" }] : [],
    state: (ctx) =>
      ctx.newProject?.ready ? ready() : unavailable(disconnected()),
    run: (ctx) => ctx.do.newProject("existing"),
    surfaces: everywhere,
    ops: ["project.create", "project.register"],
  } satisfies ActionEntry<"app">,
  {
    id: "project.sandbox",
    group: "app",
    target: "app",
    label: () => strings.core.sandbox.create,
    paletteLabel: () => strings.core.sandbox.create,
    keywords: () => text.keywords.sandbox,
    effect: "open",
    targets: (ctx) => (ctx.sandbox ? [{ kind: "app" }] : []),
    state: (ctx) => {
      if (ctx.sandbox?.exists) {
        // The one there is opens instead.
        const sandbox = ctx.projects.find((project) => project.sandbox);
        return sandbox
          ? {
              kind: "unavailable",
              reason: text.reasons.sandboxExists,
              fix: {
                id: "project.open",
                target: { kind: "project", projectId: sandbox.id },
              },
            }
          : unavailable(text.reasons.sandboxExists);
      }
      return ctx.connected ? ready() : unavailable(disconnected());
    },
    run: (ctx) => ctx.do.sandbox(),
    surfaces: computer,
    ops: ["project.create_sandbox"],
  } satisfies ActionEntry<"app">,
  {
    id: "project.remove",
    group: "project",
    target: "project",
    step: true,
    label: (target, ctx) =>
      projectOf(ctx, target.projectId)?.sandbox
        ? text.labels.sandboxRemove
        : text.labels.projectRemove,
    paletteLabel: (target, ctx) =>
      projectOf(ctx, target.projectId)?.sandbox
        ? text.labels.sandboxRemove
        : text.labels.projectRemove,
    keywords: () => text.keywords.remove,
    effect: "open",
    targets: (ctx) =>
      ctx.core
        ? ctx.projects.map((project) => ({
            kind: "project",
            projectId: project.id,
          }))
        : [],
    state: (ctx) => (ctx.connected ? ready() : unavailable(disconnected())),
    run: (ctx, target) => ctx.do.removeProject(target.projectId),
    surfaces: everywhere,
    ops: ["project.remove", "project.remove_sandbox"],
  } satisfies ActionEntry<"project">,
  {
    // ADE-269's «Запустить» in the project's header: the palette presses
    // it, so a command the owner has not confirmed still asks first.
    id: "project.run",
    group: "project",
    target: "project",
    step: true,
    stepLabel: () => text.labels.projectRun,
    label: runLabel,
    paletteLabel: runLabel,
    keywords: () => [
      ...text.keywords.start,
      ...text.keywords.stop,
      ...text.keywords.run,
    ],
    effect: "run",
    targets: (ctx) =>
      ctx.projectRuns
        ? ctx.projects.map((project) => ({
            kind: "project",
            projectId: project.id,
          }))
        : [],
    state: (ctx, target) => {
      if (!ctx.connected) return unavailable(disconnected());
      const run = ctx.projectRun(target.projectId);
      if (run === "reading")
        return { kind: "busy", reason: text.reasons.checkingRun };
      if (run === "unknown") return ready();
      if (run.busy) return { kind: "busy", reason: strings.terminal.role.busy };
      if (run.live) return ready(text.details.runLive);
      if (run.label === null)
        return {
          kind: "unavailable",
          reason: text.reasons.runUnbound,
          fix: {
            id: "project.tab",
            target: {
              kind: "tab",
              projectId: target.projectId,
              tab: "settings",
            },
          },
        };
      return ready(run.confirmed ? undefined : text.details.runAsks);
    },
    run: (ctx, target) =>
      ctx.do.runProject(
        target.projectId,
        runIntent(ctx.projectRun(target.projectId)),
      ),
    surfaces: computer,
    ops: ["project.run.start", "project.run.stop"],
  } satisfies ActionEntry<"project">,
  {
    // ADE-268: the project header's button, or the «Код» tab's on that tab.
    // It opens the folder on the computer, so elsewhere it says so. With
    // no project on screen its step lists them all (review B29).
    id: "project.openInEditor",
    group: "project",
    target: "project",
    step: true,
    label: () => strings.shell.header.openIde,
    paletteLabel: () => strings.shell.header.openIde,
    keywords: () => text.keywords.editor,
    effect: "run",
    targets: (ctx) =>
      ctx.projects.map((project) => ({
        kind: "project",
        projectId: project.id,
      })),
    state: (ctx, target) => {
      if (!ctx.editor) return unavailable(text.reasons.editorUnsupported);
      if (!projectOf(ctx, target.projectId)?.ok)
        return unavailable(text.reasons.notReady);
      return ready();
    },
    run: (ctx, target) => ctx.do.openInEditor(target.projectId),
    surfaces: { window: "here", browser: "none", phone: "none" },
    ops: [],
  } satisfies ActionEntry<"project">,
  {
    id: "terminal.new",
    group: "terminal",
    target: "project",
    step: true,
    label: () => text.labels.terminalNew,
    paletteLabel: () => text.labels.terminalNew,
    keywords: () => text.keywords.terminal,
    effect: "run",
    targets: (ctx) =>
      ctx.core
        ? ctx.projects
            .filter((project) => !project.sandbox)
            .map((project) => ({ kind: "project", projectId: project.id }))
        : [],
    state: (ctx, target) => {
      if (!ctx.connected) return unavailable(disconnected());
      if (!projectOf(ctx, target.projectId)?.ok)
        return unavailable(text.reasons.notReady);
      if (ctx.busy(target.projectId))
        return { kind: "busy", reason: strings.terminal.role.busy };
      return ready();
    },
    run: (ctx, target) => ctx.do.newTerminal(target.projectId),
    surfaces: computer,
    shortcut: () => "newTerminal",
    ops: ["terminal.create"],
  } satisfies ActionEntry<"project">,
  {
    id: "terminal.launchClient",
    group: "terminal",
    target: "client",
    step: true,
    label: (target) => launchLabel(target.program),
    paletteLabel: (target) => launchLabel(target.program),
    keywords: () => [...text.keywords.start, ...text.keywords.terminal],
    effect: "run",
    targets: (ctx) =>
      ctx.core
        ? ctx.projects
            .filter((project) => !project.sandbox)
            .flatMap((project) =>
              agentPrograms.map((program) => ({
                kind: "client" as const,
                projectId: project.id,
                program,
              })),
            )
        : [],
    state: (ctx, target) => {
      if (!ctx.connected) return unavailable(disconnected());
      if (!projectOf(ctx, target.projectId)?.ok)
        return unavailable(text.reasons.notReady);
      if (ctx.busy(target.projectId))
        return { kind: "busy", reason: strings.terminal.role.busy };
      return ctx.launch(target.projectId, target.program);
    },
    run: (ctx, target) => ctx.do.launch(target.projectId, target.program),
    surfaces: computer,
    client: (target) => agents[target.program].client,
    ops: ["terminal.create"],
  } satisfies ActionEntry<"client">,
  {
    id: "terminal.respawn",
    group: "terminal",
    target: "terminal",
    step: true,
    label: () => text.labels.terminalRespawn,
    paletteLabel: () => text.labels.terminalRespawn,
    keywords: () => text.keywords.start,
    effect: "run",
    targets: (ctx) =>
      ctx.terminals.map((terminal) => ({
        kind: "terminal",
        projectId: terminal.projectId,
        terminalId: terminal.id,
      })),
    state: (ctx, target) => {
      if (!ctx.connected) return unavailable(disconnected());
      const terminal = ctx.terminals.find(
        (each) => each.id === target.terminalId,
      );
      if (terminal?.state !== "exited" && terminal?.state !== "lost")
        return unavailable(text.reasons.stillRunning);
      if (ctx.busy(target.projectId))
        return { kind: "busy", reason: strings.terminal.role.busy };
      return ready();
    },
    run: (ctx, target) => ctx.do.respawn(target.projectId, target.terminalId),
    surfaces: computer,
    ops: ["terminal.respawn"],
  } satisfies ActionEntry<"terminal">,
  {
    id: "terminal.close",
    group: "terminal",
    target: "terminal",
    step: true,
    label: () => text.labels.terminalClose,
    paletteLabel: () => text.labels.terminalClose,
    keywords: () => text.keywords.terminal,
    effect: "run",
    targets: (ctx) =>
      ctx.terminals.map((terminal) => ({
        kind: "terminal",
        projectId: terminal.projectId,
        terminalId: terminal.id,
      })),
    state: (ctx, target) => {
      if (!ctx.connected) return unavailable(disconnected());
      if (ctx.busy(target.projectId))
        return { kind: "busy", reason: strings.terminal.role.busy };
      return ready();
    },
    run: (ctx, target) =>
      ctx.do.closeTerminal(target.projectId, target.terminalId),
    surfaces: computer,
    ops: ["terminal.close"],
  } satisfies ActionEntry<"terminal">,
  {
    id: "role.open",
    group: "agent",
    target: "role",
    noun: true,
    label: roleTitle,
    paletteLabel: roleTitle,
    effect: "run",
    targets: (ctx) =>
      ctx.roles.map((role) => ({
        kind: "role",
        projectId: role.projectId,
        roleId: role.roleId,
      })),
    state: (ctx, target) =>
      ready(text.details.agent(roleOf(ctx, target.roleId)?.state ?? "")),
    run: (ctx, target) => ctx.do.openRole(target.projectId, target.roleId),
    surfaces: everywhere,
    client: (target, ctx) => roleOf(ctx, target.roleId)?.client ?? null,
    ops: [],
  } satisfies ActionEntry<"role">,
  {
    id: "role.terminal",
    group: "agent",
    target: "role",
    step: true,
    label: () => text.labels.roleTerminal,
    paletteLabel: () => text.labels.roleTerminal,
    keywords: () => text.keywords.terminal,
    effect: "run",
    targets: (ctx) => tabRoles(ctx, (role) => !role.managed),
    state: (ctx, target) =>
      ctx.roleHeader(target.roleId, "role.terminal") ?? ready(),
    run: (ctx, target) =>
      ctx.do.openRole(target.projectId, target.roleId, "terminal"),
    surfaces: everywhere,
    ops: [],
  } satisfies ActionEntry<"role">,
  {
    id: "role.dialogue",
    group: "agent",
    target: "role",
    step: true,
    label: () => text.labels.roleDialogue,
    paletteLabel: () => text.labels.roleDialogue,
    keywords: () => text.keywords.dialogue,
    effect: "run",
    targets: (ctx) => tabRoles(ctx, (role) => !role.managed && !role.sandbox),
    state: (ctx, target) =>
      ctx.roleHeader(target.roleId, "role.dialogue") ??
      (ctx.connected ? ready() : unavailable(disconnected())),
    run: (ctx, target) =>
      ctx.do.openRole(target.projectId, target.roleId, "dialogue"),
    surfaces: everywhere,
    ops: [],
  } satisfies ActionEntry<"role">,
  roleEntry({
    id: "role.modeTerminal",
    label: (target, ctx) => {
      const tab = roleOf(ctx, target.roleId)?.terminal;
      return tab
        ? dialogueModeLabel(tab, false)
        : strings.terminal.dialogue.mode.back;
    },
    stepLabel: () => strings.terminal.dialogue.mode.back,
    keywords: () => [...text.keywords.terminal, ...text.keywords.resume],
    effect: "run",
    keep: (role) =>
      !role.sandbox && dialogueModes(role.terminal).includes(false),
    own: busyOnly,
    ops: ["agent.relaunch"],
  }),
  roleEntry({
    id: "role.modeDialogue",
    label: () => strings.terminal.dialogue.mode.continueDialogue,
    keywords: () => [...text.keywords.dialogue, ...text.keywords.resume],
    effect: "run",
    keep: (role) =>
      !role.sandbox && dialogueModes(role.terminal).includes(true),
    own: busyOnly,
    ops: ["agent.relaunch"],
  }),
  {
    id: "role.start",
    group: "agent",
    target: "role",
    step: true,
    label: () => text.labels.roleStart,
    paletteLabel: () => text.labels.roleStart,
    keywords: () => text.keywords.start,
    effect: "run",
    targets: (ctx) =>
      ctx.roles
        .filter(
          (role) =>
            (role.terminal || role.waiting) && !stoppedDialogueModes(role),
        )
        .map((role) => ({
          kind: "role",
          projectId: role.projectId,
          roleId: role.roleId,
        })),
    state: (ctx, target) => {
      const role = roleOf(ctx, target.roleId);
      // The roster's own start button: off while an operation runs.
      if (role?.waiting) {
        if (!ctx.connected) return unavailable(disconnected());
        return ctx.busy(target.projectId)
          ? { kind: "busy", reason: strings.terminal.role.busy }
          : ready(role.state);
      }
      return roleState(ctx, target, "role.start", (facts) =>
        facts.terminal.state === "running"
          ? unavailable(text.reasons.running)
          : fromReason(facts, roleBusyReason(facts)),
      );
    },
    run: (ctx, target) => {
      if (roleOf(ctx, target.roleId)?.waiting)
        ctx.do.startRole(target.projectId, target.roleId);
      else ctx.do.roleAction(target.projectId, target.roleId, "role.start");
    },
    surfaces: computer,
    client: (target, ctx) => roleOf(ctx, target.roleId)?.client ?? null,
    ops: ["agent.start", "agent.relaunch"],
  } satisfies ActionEntry<"role">,
  roleEntry({
    id: "role.stop",
    label: () => text.labels.roleStop,
    keywords: () => text.keywords.stop,
    effect: "run",
    own: (facts) => fromReason(facts, stopReason(facts)),
    ops: ["agent.stop"],
    surfaces: computer,
  }),
  // Review B18: a working agent's «⋯» says «Перезапустить ту же сессию»;
  // a stopped one resumes. Either name finds it.
  roleEntry({
    id: "role.resume",
    label: (target, ctx) =>
      roleOf(ctx, target.roleId)?.terminal?.state === "running"
        ? strings.terminal.role.restartSession
        : text.labels.roleResume,
    keywords: () => [...text.keywords.resume, ...text.keywords.sameSession],
    effect: "run",
    keep: (role) => !role.sandbox && !stoppedDialogueModes(role),
    own: (facts) => fromReason(facts, resumeReason(facts)),
    ops: ["agent.relaunch"],
    surfaces: computer,
  }),
  roleEntry({
    id: "role.restart",
    label: () => text.labels.roleRestart,
    keywords: () => text.keywords.restart,
    effect: "run",
    own: busyOnly,
    ops: ["agent.relaunch"],
    surfaces: computer,
  }),
  roleEntry({
    id: "role.changeModel",
    label: () => text.labels.roleModel,
    keywords: () => text.keywords.model,
    effect: "open",
    // The stand-in has no model to choose (ADE-23b N8).
    keep: (role) => !role.sandbox,
    own: busyOnly,
    ops: ["agent.relaunch"],
  }),
  roleEntry({
    id: "role.replace",
    stepLabel: () => strings.handover.menu,
    label: (target, ctx) => {
      const role = roleOf(ctx, target.roleId);
      return replacementLabel(role?.client, role?.sandbox);
    },
    keywords: () => text.keywords.replace,
    effect: "open",
    own: busyOnly,
    ops: ["agent.relaunch", "agent.handover_pack", "agent.handover_confirm"],
  }),
  roleEntry({
    id: "role.changeAccount",
    label: () => strings.terminal.role.moveMenu,
    keywords: () => text.keywords.account,
    effect: "open",
    keep: (role) => role.canMoveSession === true,
    own: busyOnly,
    ops: ["account.move", "agent.relaunch"],
  }),
  roleEntry({
    id: "role.changeSet",
    label: () => strings.control.role.changeSet,
    effect: "open",
    keep: (role, ctx) =>
      !role.sandbox && ctx.roleSet(role.roleId, role.projectId),
    own: () => ready(),
    ops: ["role.set_control"],
  }),
  // ADE-289's settings in «⋯», on its rules (review B17).
  roleEntry({
    id: "role.compaction",
    label: () => strings.control.role.compactionSettings,
    keywords: () => text.keywords.compaction,
    effect: "open",
    keep: (role, ctx) =>
      !role.sandbox &&
      ctx.roleForms(role.roleId, role.terminal?.agent?.client).compaction,
    own: () => ready(),
    ops: ["role.set_control"],
  }),
  roleEntry({
    id: "role.recovery",
    label: () => strings.control.recovery.menu,
    keywords: () => text.keywords.recovery,
    effect: "open",
    keep: (role, ctx) => !role.sandbox && ctx.roleForms(role.roleId).recovery,
    own: () => ready(),
    ops: ["role.recovery.set"],
  }),
  roleEntry({
    id: "role.remove",
    label: () => text.labels.roleRemove,
    keywords: () => text.keywords.remove,
    effect: "open",
    keep: (role) => !role.sandbox,
    own: busyOnly,
    ops: ["role.remove"],
  }),
  {
    id: "task.open",
    group: "navigation",
    target: "task",
    label: (target, ctx) => foundOf(ctx, "task", target.taskId)?.title ?? "",
    paletteLabel: (target, ctx) =>
      foundOf(ctx, "task", target.taskId)?.title ?? "",
    keywords: () => text.keywords.task,
    effect: "run",
    targets: (ctx) =>
      foundItems(ctx, "task").map((item) => ({
        kind: "task",
        projectId: item.projectId,
        taskId: item.id,
      })),
    state: (ctx, target) => {
      const item = foundOf(ctx, "task", target.taskId);
      const state = item?.state ?? "";
      return ready(
        text.details.task(
          item?.detail ?? "",
          state in text.taskStates
            ? text.taskStates[state as keyof typeof text.taskStates]
            : state,
        ),
      );
    },
    run: (ctx, target) => {
      const key = foundOf(ctx, "task", target.taskId)?.taskKey;
      if (key) ctx.do.openTask(target.projectId, key);
    },
    surfaces: everywhere,
    ops: ["search.query"],
  } satisfies ActionEntry<"task">,
  {
    id: "mail.open",
    group: "navigation",
    target: "mail",
    label: (target, ctx) => foundOf(ctx, "mail", target.mailId)?.title ?? "",
    paletteLabel: (target, ctx) =>
      foundOf(ctx, "mail", target.mailId)?.title ?? "",
    keywords: () => text.keywords.mail,
    effect: "run",
    targets: (ctx) =>
      foundItems(ctx, "mail").map((item) => ({
        kind: "mail",
        projectId: item.projectId,
        mailId: item.id,
      })),
    state: (ctx, target) => {
      const item = foundOf(ctx, "mail", target.mailId);
      const kind = item?.state ?? "";
      return ready(
        text.details.mail(
          kind in text.mailKinds
            ? text.mailKinds[kind as keyof typeof text.mailKinds]
            : kind,
          item?.detail ?? null,
        ),
      );
    },
    run: (ctx, target) => {
      const item = foundOf(ctx, "mail", target.mailId);
      if (item) ctx.do.openMail(item);
    },
    surfaces: everywhere,
    ops: ["search.query"],
  } satisfies ActionEntry<"mail">,
  {
    id: "account.add",
    group: "app",
    target: "app",
    label: () => text.labels.accountAdd,
    paletteLabel: () => text.labels.accountAdd,
    keywords: () => text.keywords.account,
    effect: "open",
    targets: (ctx) => (ctx.core ? [{ kind: "app" }] : []),
    state: () => ready(),
    run: (ctx) => ctx.do.addAccount(),
    surfaces: everywhere,
    ops: ["account.register", "account.create"],
  } satisfies ActionEntry<"app">,
  {
    id: "notices.open",
    group: "app",
    target: "app",
    label: () => text.labels.notices,
    paletteLabel: () => text.labels.notices,
    keywords: () => text.keywords.notices,
    effect: "open",
    targets: (ctx) => (ctx.notices === null ? [] : [{ kind: "app" }]),
    state: (ctx) =>
      (ctx.notices ?? 0) > 0 ? ready() : unavailable(text.reasons.noNotices),
    run: (ctx) => ctx.do.notices(),
    surfaces: everywhere,
    ops: [],
  } satisfies ActionEntry<"app">,
  {
    id: "palette.clearRecent",
    group: "app",
    target: "app",
    label: () => text.labels.clearRecent,
    paletteLabel: () => text.labels.clearRecent,
    effect: "run",
    targets: () => [{ kind: "app" }],
    // An empty list is normal: its reason is a note, not a warning.
    state: (ctx) =>
      ctx.recent.length > 0
        ? ready()
        : { ...unavailable(text.reasons.noRecent), quiet: true },
    run: (ctx) => ctx.do.clearRecent(),
    surfaces: everywhere,
    ops: [],
  } satisfies ActionEntry<"app">,
];

/** Ids an earlier release used, by the id that replaced them. */
export const renamedActions: Readonly<Record<string, ActionId>> = {};

export function actionEntry(id: string): ActionEntry | undefined {
  const current = renamedActions[id] ?? id;
  return actionRegistry.find((entry) => entry.id === current);
}

export function sameTarget(a: Target, b: Target): boolean {
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
  return [...keys].every((key) => Reflect.get(a, key) === Reflect.get(b, key));
}

/** The entry's state on this surface: a row the surface cannot run says why. */
export function stateOn(
  entry: ActionEntry,
  ctx: ActionContext,
  target: Target,
): ActionState {
  const reach = entry.surfaces[ctx.surface];
  if (reach === "none") return unavailable(text.reasons.computerOnly);
  const state = entry.state(ctx, target);
  if (reach === "computer" && state.kind === "ready")
    return ready(
      state.detail ? `${state.detail} · ${text.onComputer}` : text.onComputer,
    );
  return state;
}

/** Whether the entry applies to the target now. */
export function applies(
  entry: ActionEntry,
  ctx: ActionContext,
  target: Target,
): boolean {
  return (
    target.kind === entry.target &&
    entry.targets(ctx).some((each) => sameTarget(each, target))
  );
}

/**
 * What ⌘T does on the page now: opens a terminal in the open project.
 * Undefined where it does nothing: no project is open, or its state says
 * why not. The keys and the macOS menu (platform.md 8) both ask here.
 */
export function newTerminalHere(ctx: ActionContext): (() => void) | undefined {
  const projectId = ctx.place.projectId;
  const entry = actionEntry("terminal.new");
  if (!projectId || !entry) return undefined;
  const target = { kind: "project", projectId } as const;
  return applies(entry, ctx, target) &&
    entry.state(ctx, target).kind === "ready"
    ? () => entry.run(ctx, target)
    : undefined;
}

/** The thing a target names, for the chip beside a row and the breadcrumb. */
export function targetName(ctx: ActionContext, target: Target): string {
  switch (target.kind) {
    case "app":
    case "section":
    case "page":
      return "";
    case "setting":
    case "project":
    case "tab":
    case "client":
    case "terminal":
      return target.kind === "setting" && !target.projectId
        ? ""
        : (projectOf(ctx, target.projectId ?? "")?.name ?? "");
    case "role": {
      const role = roleOf(ctx, target.roleId);
      const project = projectOf(ctx, target.projectId)?.name;
      return [role?.title, project].filter(Boolean).join(" · ");
    }
    case "task":
    case "mail":
      return projectOf(ctx, target.projectId)?.name ?? "";
  }
}

/** A terminal's own name, for its rows' chip. */
export function terminalName(ctx: ActionContext, target: Target): string {
  if (target.kind !== "terminal") return "";
  const terminal = ctx.terminals.find((each) => each.id === target.terminalId);
  const project = projectOf(ctx, target.projectId)?.name;
  return [terminal?.title, project].filter(Boolean).join(" · ");
}
