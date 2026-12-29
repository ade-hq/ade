// What the palette lists for a query (ADE-281), from the action registry and
// the context alone, so the registry test reads the same rows the owner sees.
import type { ActionContext } from "../../actions/context";
import { recentId, recentShown } from "../../actions/recent";
import {
  actionEntry,
  actionRegistry,
  applies,
  roleOf,
  sameTarget,
  stateOn,
  targetName,
  terminalName,
  type ActionEntry,
} from "../../actions/registry";
import type {
  ActionId,
  ActionState,
  ShortcutId,
  Target,
} from "../../actions/types";
import type { ClientIconId } from "../../clients/marks";
import { strings } from "../../strings";
import { roleTitleSearchTerms } from "../../team/role-titles";

const text = strings.actions;

export type Scope =
  "all" | "commands" | "projects" | "agents" | "tasks" | "mail";

/** The chips under the field: tasks and mail where a core searches them. */
export function scopesOf(ctx: ActionContext): readonly Scope[] {
  return ctx.core
    ? ["all", "commands", "projects", "agents", "tasks", "mail"]
    : ["all", "commands", "projects", "agents"];
}

export type View =
  | { kind: "search" }
  /** A project's or an agent's actions. */
  | { kind: "actions"; noun: Target }
  /** The targets of a command that had none on screen. */
  | { kind: "step"; id: ActionId; label: string; focusAccount?: true };

export type GroupId =
  | "recent"
  | "here"
  | "app"
  | "commands"
  | "agents"
  | "tasks"
  | "mail"
  /** Why the core's tasks and mail are missing. */
  | "found"
  | "projects"
  | "sections"
  | "settings"
  | "nounActions"
  | "targets"
  | "navigation"
  | "project"
  | "agent"
  | "terminal";

export interface Row {
  key: string;
  /** `note` says why something is missing and runs nothing. */
  kind: "action" | "step" | "more" | "all" | "note";
  id?: ActionId;
  /** A search for the account shortcut opens replacement at its account field. */
  focusAccount?: true;
  target?: Target;
  label: string;
  /** Where the bold part of the label is, by the query's words. */
  marks: readonly (readonly [number, number])[];
  /** The target's name, beside the label. */
  chip: string;
  state: ActionState;
  /** It names a thing whose actions → opens. */
  noun: boolean;
  shortcut?: ShortcutId;
  client: ClientIconId | null;
  /** «Ещё N»: the group it opens. */
  group?: GroupId;
  score: number;
}

export interface Group {
  id: GroupId;
  title: string;
  rows: Row[];
}

const perGroup = 5;

const accountQuery = (query: string) =>
  Boolean(query.trim()) &&
  matchScore(query, text.labels.roleAccount, [], "") >= 60;

/** Match the shortcut as a phrase so it does not also match “Change model”. */
const accountAliasScore = (id: ActionId, query: string) =>
  (id === "role.replace" || id === "role.changeAccount") && accountQuery(query)
    ? 40
    : 0;

function replacementAccount(ctx: ActionContext, target: Target) {
  if (target.kind !== "role") return false;
  const role = roleOf(ctx, target.roleId);
  return (
    role &&
    !role.sandbox &&
    role.client !== "antigravity" &&
    !role.canMoveSession
  );
}

/** Case, ё and compatibility forms folded, as the core folds them (card B). */
export function fold(value: string): string {
  return value.normalize("NFKC").toLowerCase().replaceAll("ё", "е");
}

function wordsOf(value: string): string[] {
  return fold(value)
    .split(/[^\p{L}\p{N}]+/u)
    .filter(Boolean);
}

/**
 * How well a row answers the query: 0 is no match. Each word of the query
 * is a prefix of a word of the label, then of its keywords, then of the
 * target's name; a longer query also matches inside the label.
 */
export function matchScore(
  query: string,
  label: string,
  keywords: readonly string[],
  chip: string,
): number {
  const needle = fold(query).trim();
  if (!needle) return 1;
  const asked = wordsOf(needle);
  if (asked.length === 0) return 0;
  const folded = fold(label);
  const own = wordsOf(label);
  const covered = (words: readonly string[]) =>
    asked.every((word) => words.some((each) => each.startsWith(word)));
  if (folded === needle) return 100;
  if (covered(own)) return folded.startsWith(needle) ? 80 : 60;
  const extra = keywords.flatMap(wordsOf);
  if (covered([...own, ...extra])) return 40;
  if (covered([...own, ...extra, ...wordsOf(chip)])) return 20;
  if (needle.length >= 3 && folded.includes(needle)) return 10;
  return 0;
}

/** The label's parts the query's words start. */
export function marksOf(
  query: string,
  label: string,
): (readonly [number, number])[] {
  const folded = fold(label);
  if (folded.length !== label.length) return [];
  const marks: (readonly [number, number])[] = [];
  for (const word of wordsOf(query)) {
    for (
      let at = folded.indexOf(word);
      at >= 0;
      at = folded.indexOf(word, at + 1)
    ) {
      const before = folded[at - 1];
      if (at === 0 || !before || !/[\p{L}\p{N}]/u.test(before)) {
        marks.push([at, at + word.length]);
        break;
      }
    }
  }
  return marks.sort((a, b) => a[0] - b[0]);
}

function chipOf(ctx: ActionContext, target: Target): string {
  return target.kind === "terminal"
    ? terminalName(ctx, target)
    : targetName(ctx, target);
}

/**
 * What the chip shows. A project's or an agent's own row is named by it, so
 * its chip keeps only where it is.
 */
function shownChip(
  ctx: ActionContext,
  entry: ActionEntry,
  target: Target,
): string {
  if (!entry.noun) return chipOf(ctx, target);
  return target.kind === "role"
    ? targetName(ctx, { kind: "project", projectId: target.projectId })
    : "";
}

function roleSearchTerms(
  ctx: ActionContext,
  target?: Target,
): readonly string[] {
  const role = target?.kind === "role" ? roleOf(ctx, target.roleId) : undefined;
  return role ? roleTitleSearchTerms(role.title, role.savedTitle) : [];
}

function actionRow(
  ctx: ActionContext,
  entry: ActionEntry,
  target: Target,
  query: string,
  options: { chip: boolean },
): Row {
  const label = entry.paletteLabel(target, ctx);
  const chip = options.chip ? shownChip(ctx, entry, target) : "";
  return {
    key: recentId(entry.id, target),
    kind: "action",
    id: entry.id,
    focusAccount:
      entry.id === "role.replace" &&
      accountQuery(query) &&
      replacementAccount(ctx, target)
        ? true
        : undefined,
    target,
    label,
    marks: query.trim() ? marksOf(query, label) : [],
    chip,
    state: stateOn(entry, ctx, target),
    noun: entry.noun === true,
    shortcut: entry.shortcut?.(target),
    client: entry.client?.(target, ctx) ?? null,
    score: Math.max(
      matchScore(
        query,
        label,
        [...(entry.keywords?.() ?? []), ...roleSearchTerms(ctx, target)],
        chipOf(ctx, target),
      ),
      accountAliasScore(entry.id, query),
    ),
  };
}

/**
 * A command before its target is chosen, one row per way it is said:
 * «Запустить Claude ›» and «Запустить Codex ›», «Удалить песочницу… ›».
 */
function stepRow(
  entry: ActionEntry,
  query: string,
  label: string,
  also: readonly string[] = [],
): Row {
  return {
    key: `step:${entry.id}:${label}`,
    kind: "step",
    id: entry.id,
    focusAccount:
      entry.id === "role.replace" && accountQuery(query) ? true : undefined,
    label,
    marks: query.trim() ? marksOf(query, label) : [],
    chip: "",
    state: { kind: "ready" },
    noun: true,
    client: null,
    score: Math.max(
      matchScore(query, label, [...(entry.keywords?.() ?? []), ...also], ""),
      accountAliasScore(entry.id, query),
    ),
  };
}

/** The step a target is listed under. */
function stepOf(ctx: ActionContext, entry: ActionEntry, target: Target) {
  return entry.stepLabel?.() ?? entry.paletteLabel(target, ctx);
}

/** The target an entry acts on in the current place, if one is on screen. */
function placeTargets(ctx: ActionContext, entry: ActionEntry): Target[] {
  const { projectId, roleId } = ctx.place;
  const all = entry.targets(ctx);
  switch (entry.target) {
    case "project":
      return all.filter(
        (target) => target.kind === "project" && target.projectId === projectId,
      );
    case "tab":
    case "client":
    case "terminal":
      return all.filter(
        (target) =>
          "projectId" in target &&
          projectId !== null &&
          target.projectId === projectId,
      );
    case "role":
      return all.filter(
        (target) => target.kind === "role" && target.roleId === roleId,
      );
    default:
      return all;
  }
}

function resultGroup(entry: ActionEntry): GroupId {
  if (entry.id === "project.open") return "projects";
  if (entry.id === "role.open") return "agents";
  if (entry.id === "task.open") return "tasks";
  if (entry.id === "mail.open") return "mail";
  if (entry.id === "nav.section") return "sections";
  if (entry.group === "settings") return "settings";
  return "commands";
}

const groupOrder: readonly GroupId[] = [
  "commands",
  "agents",
  "tasks",
  "mail",
  "found",
  "projects",
  "sections",
  "settings",
];

function inScope(group: GroupId, scope: Scope): boolean {
  if (scope === "all") return true;
  if (scope === "commands")
    return group === "commands" || group === "sections" || group === "settings";
  if (group === "found") return scope === "tasks" || scope === "mail";
  return group === scope;
}

/** Every row a query can reach, before limits. */
function searchRows(ctx: ActionContext, query: string): Map<GroupId, Row[]> {
  const groups = new Map<GroupId, Row[]>();
  const add = (group: GroupId, row: Row) => {
    if (row.score <= 0) return;
    groups.set(group, [...(groups.get(group) ?? []), row]);
  };
  for (const entry of actionRegistry) {
    const group = resultGroup(entry);
    const placed =
      entry.noun ||
      entry.target === "app" ||
      entry.target === "section" ||
      entry.target === "page" ||
      entry.target === "setting"
        ? entry.targets(ctx)
        : placeTargets(ctx, entry);
    for (const target of placed) {
      const row = actionRow(ctx, entry, target, query, { chip: true });
      add(group, {
        ...row,
        score: Math.max(row.score, foundScore(ctx, target, query)),
      });
    }
    // Nothing of the command's on screen: a step that lists its targets.
    // With one on screen the others are in their project's or agent's actions.
    if (!entry.step || placed.length > 0) continue;
    if (entry.id === "role.changeAccount" && ctx.place.roleId) continue;
    const targets = entry.targets(ctx);
    const labels = new Set(targets.map((target) => stepOf(ctx, entry, target)));
    // A step of its own label is found by its targets' labels too.
    const also = entry.stepLabel
      ? targets.map((target) => entry.paletteLabel(target, ctx))
      : [];
    for (const label of labels) add(group, stepRow(entry, query, label, also));
  }
  return groups;
}

/**
 * The core already matched its tasks, mail and agents for this query, on a
 * key or the body too, where the label alone may not show it: a key equal to
 * the query ranks as an exact name, the rest below the palette's own
 * matches. An answer to another query adds nothing.
 */
function foundScore(ctx: ActionContext, target: Target, query: string): number {
  if (fold(ctx.found.query.trim()) !== fold(query.trim())) return 0;
  const named =
    target.kind === "task"
      ? { kind: "task", id: target.taskId }
      : target.kind === "mail"
        ? { kind: "mail", id: target.mailId }
        : target.kind === "role" && target.roleId
          ? { kind: "role", id: target.roleId }
          : null;
  if (!named) return 0;
  const item = ctx.found.items.find(
    (each) => each.kind === named.kind && each.id === named.id,
  );
  if (!item) return 0;
  if (
    item.kind !== "mail" &&
    item.detail &&
    fold(item.detail) === fold(query).trim()
  )
    return 100;
  return item.kind === "mail" ? 25 : 30;
}

/** Why the core's tasks and mail are not among the results. */
function foundNote(ctx: ActionContext): Group | undefined {
  const reasons = {
    offline: text.reasons.foundOffline,
    unsupported: text.reasons.foundUnsupported,
    failed: text.reasons.foundFailed,
  } as const;
  const status = ctx.found.status;
  const note = (label: string, state: Row["state"]): Group => ({
    id: "found",
    title: text.groups.found,
    rows: [
      {
        key: "note:found",
        kind: "note",
        label,
        marks: [],
        chip: "",
        state,
        noun: false,
        client: null,
        score: 1,
      },
    ],
  });
  // The core stopped reading tasks or mail at the limit or at its cap of the
  // newest 5,000 (docs/contracts/search.md).
  if (status === "ready" && ctx.found.more)
    return note(text.labels.foundMore, {
      kind: "ready",
      detail: text.reasons.foundMore,
    });
  if (status !== "offline" && status !== "unsupported" && status !== "failed")
    return undefined;
  return note(text.labels.foundOff, {
    kind: "unavailable",
    reason: reasons[status],
  });
}

/** A project's or an agent's actions, in the registry's order. */
export function nounActions(ctx: ActionContext, noun: Target): Row[] {
  const rows: Row[] = [];
  for (const entry of actionRegistry) {
    if (entry.noun) continue;
    for (const target of entry.targets(ctx)) {
      const belongs =
        noun.kind === "role"
          ? target.kind === "role" && target.roleId === noun.roleId
          : noun.kind === "project" &&
            target.kind !== "role" &&
            target.kind !== "setting" &&
            "projectId" in target &&
            target.projectId === noun.projectId;
      if (belongs)
        rows.push(
          actionRow(ctx, entry, target, "", {
            chip: target.kind === "terminal",
          }),
        );
    }
  }
  return rows;
}

/** A role's or a project's main actions: «Здесь», and the best match's own. */
function mainActions(ctx: ActionContext, noun: Target): Row[] {
  const pick = (id: ActionId, target: Target): Row[] => {
    const entry = actionEntry(id);
    return entry && applies(entry, ctx, target)
      ? [actionRow(ctx, entry, target, "", { chip: false })]
      : [];
  };
  if (noun.kind === "role") {
    const role = roleOf(ctx, noun.roleId);
    const running = role?.terminal?.state === "running";
    return [
      ...pick("role.dialogue", noun),
      ...pick("role.modeTerminal", noun),
      ...pick("role.modeDialogue", noun),
      ...pick(running ? "role.stop" : "role.start", noun),
      ...pick("role.restart", noun),
      ...pick("role.changeModel", noun),
      ...pick("role.replace", noun),
      ...pick("role.changeAccount", noun),
    ];
  }
  if (noun.kind === "project")
    return [
      ...pick("terminal.new", noun),
      ...pick("project.run", noun),
      ...pick("project.openInEditor", noun),
      ...(actionEntry("terminal.launchClient")
        ?.targets(ctx)
        .filter(
          (target) =>
            target.kind === "client" && target.projectId === noun.projectId,
        )
        .flatMap((target) => pick("terminal.launchClient", target)) ?? []),
    ];
  return [];
}

function hereGroup(ctx: ActionContext): Group | undefined {
  const { projectId, roleId } = ctx.place;
  const role = roleId ? roleOf(ctx, roleId) : undefined;
  if (role) {
    const rows = mainActions(ctx, {
      kind: "role",
      projectId: role.projectId,
      roleId: role.roleId,
    });
    const name = targetName(ctx, {
      kind: "role",
      projectId: role.projectId,
      roleId: role.roleId,
    });
    return rows.length
      ? { id: "here", title: text.groups.here(name), rows }
      : undefined;
  }
  const project = ctx.projects.find((each) => each.id === projectId);
  if (project) {
    const rows = mainActions(ctx, { kind: "project", projectId: project.id });
    return rows.length
      ? { id: "here", title: text.groups.here(project.name), rows }
      : undefined;
  }
  const entry = actionEntry("project.new");
  const app: Target = { kind: "app" };
  if (!entry || !applies(entry, ctx, app)) return undefined;
  const section = ctx.sections.find((each) => each.id === ctx.place.section);
  return {
    id: "here",
    title: text.groups.here(section?.title ?? ""),
    rows: [actionRow(ctx, entry, app, "", { chip: false })],
  };
}

function recentGroup(ctx: ActionContext): Group | undefined {
  const rows = ctx.recent
    .flatMap((item) => {
      const entry = actionEntry(item.id);
      return entry && applies(entry, ctx, item.target)
        ? [actionRow(ctx, entry, item.target, "", { chip: true })]
        : [];
    })
    .slice(0, recentShown);
  return rows.length
    ? { id: "recent", title: text.groups.recent, rows }
    : undefined;
}

/** «Приложение»: «Новый проект» where «Здесь» has not got it, and «Настройки». */
function appGroup(
  ctx: ActionContext,
  here: Group | undefined,
): Group | undefined {
  const app: Target = { kind: "app" };
  const settings: Target = { kind: "section", section: "settings" };
  const project = actionEntry("project.new");
  const section = actionEntry("nav.section");
  const rows = [
    ...(project &&
    applies(project, ctx, app) &&
    !here?.rows.some((row) => row.id === "project.new")
      ? [actionRow(ctx, project, app, "", { chip: false })]
      : []),
    ...(section && applies(section, ctx, settings)
      ? [actionRow(ctx, section, settings, "", { chip: false })]
      : []),
  ];
  return rows.length ? { id: "app", title: text.groups.app, rows } : undefined;
}

const titles: Record<GroupId, () => string> = {
  recent: () => text.groups.recent,
  here: () => "",
  app: () => text.groups.app,
  commands: () => text.groups.commands,
  agents: () => text.groups.agents,
  tasks: () => text.groups.tasks,
  mail: () => text.groups.mail,
  found: () => text.groups.found,
  projects: () => text.groups.projects,
  sections: () => text.groups.sections,
  settings: () => text.groups.settings,
  nounActions: () => "",
  targets: () => "",
  navigation: () => text.groups.navigation,
  project: () => text.groups.project,
  agent: () => text.groups.agent,
  terminal: () => text.groups.terminal,
};

const best = (rows: readonly Row[]) =>
  rows.reduce((top, row) => Math.max(top, row.score), 0);

function bySearch(
  ctx: ActionContext,
  query: string,
  scope: Scope,
  expanded: ReadonlySet<GroupId>,
): Group[] {
  const found = searchRows(ctx, query);
  const note = foundNote(ctx);
  if (note) found.set("found", note.rows);
  const ordered = groupOrder
    .filter((id) => inScope(id, scope) && (found.get(id)?.length ?? 0) > 0)
    .map((id) => ({
      id,
      rows: [...(found.get(id) ?? [])].sort((a, b) => b.score - a.score),
    }))
    .sort((a, b) => best(b.rows) - best(a.rows));
  const groups: Group[] = ordered.map(({ id, rows }) => {
    const limited = scope === "all" && !expanded.has(id);
    const shown = limited ? rows.slice(0, perGroup) : rows;
    const more = rows.length - shown.length;
    return {
      id,
      title: titles[id](),
      rows: more
        ? [
            ...shown,
            {
              key: `more:${id}`,
              kind: "more",
              label: text.more(more),
              marks: [],
              chip: "",
              state: { kind: "ready" },
              noun: false,
              client: null,
              group: id,
              score: 0,
            },
          ]
        : shown,
    };
  });
  // The best match names an agent or a project: its main actions follow it.
  const top = groups[0]?.rows[0];
  if (scope === "all" && top?.noun && top.kind === "action" && top.target) {
    const actions = mainActions(ctx, top.target).filter(
      (row) => row.state.kind !== "unavailable",
    );
    const all = nounActions(ctx, top.target).length;
    if (actions.length) {
      const name = chipOf(ctx, top.target) || top.label;
      groups.splice(1, 0, {
        id: "nounActions",
        title: text.groups.actionsOf(name),
        rows: [
          ...actions.slice(0, 4).map((row) => ({
            ...row,
            key: `top:${row.key}`,
          })),
          {
            key: `all:${top.key}`,
            kind: "all",
            target: top.target,
            label: text.allActions(all),
            marks: [],
            chip: "",
            state: { kind: "ready" },
            noun: true,
            client: null,
            score: 0,
          },
        ],
      });
    }
  }
  return groups;
}

/** Everything a scope holds, for a chip chosen with an empty query. */
function browse(ctx: ActionContext, scope: Scope): Group[] {
  const found = searchRows(ctx, "");
  return groupOrder
    .filter((id) => inScope(id, scope) && (found.get(id)?.length ?? 0) > 0)
    .map((id) => ({ id, title: titles[id](), rows: found.get(id) ?? [] }));
}

export function paletteGroups(
  ctx: ActionContext,
  query: string,
  scope: Scope,
  view: View,
  expanded: ReadonlySet<GroupId> = new Set(),
): Group[] {
  const asked = query.trim();
  if (view.kind === "step") {
    const entry = actionEntry(view.id);
    if (!entry) return [];
    const rows = entry
      .targets(ctx)
      .filter((target) => stepOf(ctx, entry, target) === view.label)
      .map((target) => actionRow(ctx, entry, target, query, { chip: true }))
      .map((row): Row => ({
        ...row,
        focusAccount:
          view.focusAccount && row.target && replacementAccount(ctx, row.target)
            ? true
            : undefined,
        // The command is chosen; the query names its target.
        score: asked
          ? matchScore(query, row.chip, roleSearchTerms(ctx, row.target), "")
          : 1,
      }))
      .filter((row) => row.score > 0);
    return rows.length
      ? [
          {
            id: "targets",
            title: text.groups.targets(view.label),
            rows,
          },
        ]
      : [];
  }
  if (view.kind === "actions") {
    const rows = nounActions(ctx, view.noun)
      .map((row) => ({
        ...row,
        score: asked ? matchScore(query, row.label, [], row.chip) : 1,
        marks: asked ? marksOf(query, row.label) : [],
      }))
      .filter((row) => row.score > 0);
    const groups = new Map<GroupId, Row[]>();
    for (const row of rows) {
      const group = (row.id && actionEntry(row.id)?.group) ?? "project";
      const id: GroupId =
        group === "settings" || group === "app" ? "project" : group;
      groups.set(id, [...(groups.get(id) ?? []), row]);
    }
    return [...groups].map(([id, list]) => ({
      id,
      title: titles[id](),
      rows: list,
    }));
  }
  if (asked) return bySearch(ctx, query, scope, expanded);
  if (scope !== "all") return browse(ctx, scope);
  const here = hereGroup(ctx);
  return [recentGroup(ctx), here, appGroup(ctx, here)].filter(
    (group): group is Group => group !== undefined,
  );
}

/** The rows in the order the arrows move through them. */
export function flatRows(groups: readonly Group[]): Row[] {
  return groups.flatMap((group) => group.rows);
}

/** Finds a row for this action and target among the groups. */
export function findRow(
  groups: readonly Group[],
  id: ActionId,
  target?: Target,
): Row | undefined {
  return flatRows(groups).find(
    (row) =>
      row.id === id &&
      (target === undefined ||
        (row.target !== undefined && sameTarget(row.target, target))),
  );
}

/** The breadcrumb of an open noun's actions or a command's targets. */
export function viewTitle(ctx: ActionContext, view: View): string {
  if (view.kind === "actions") {
    const name = chipOf(ctx, view.noun);
    if (name) return name;
    const entry = actionEntry(
      view.noun.kind === "role" ? "role.open" : "project.open",
    );
    return entry ? entry.paletteLabel(view.noun, ctx) : "";
  }
  if (view.kind === "step") return view.label;
  return "";
}
