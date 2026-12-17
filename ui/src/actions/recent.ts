// The palette's «Недавние», kept on this device (ADE-281): up to 20 of what
// the owner opened or ran, newest first, six shown. Titles are read live
// when the list is drawn; an item whose target is gone is not drawn. A task
// or a message found by the core keeps what the search said of it, since
// only a search names it again.
import type { FoundItem } from "./context";
import type { ActionId, Target } from "./types";

export interface RecentItem {
  id: ActionId;
  target: Target;
  /** When it was opened or run, in milliseconds. */
  at: number;
  /** A found task or message as it was when opened. */
  item?: FoundItem;
}

export const recentKey = "ade.ui.palette.recent.v1";
export const recentKept = 20;
export const recentShown = 6;

/** One string per action and target, whatever order their fields came in. */
export function recentId(id: string, target: Target): string {
  const fields = Object.entries(target).sort(([a], [b]) => a.localeCompare(b));
  return JSON.stringify([id, fields]);
}

export function remember(
  list: readonly RecentItem[],
  item: RecentItem,
): RecentItem[] {
  const key = recentId(item.id, item.target);
  return [
    item,
    ...list.filter((entry) => recentId(entry.id, entry.target) !== key),
  ].slice(0, recentKept);
}

function isTarget(value: unknown): value is Target {
  if (typeof value !== "object" || value === null) return false;
  const kind: unknown = Reflect.get(value, "kind");
  if (typeof kind !== "string") return false;
  return Object.values(value).every(
    (field) => typeof field === "string" || field === undefined,
  );
}

const itemText = [
  "projectId",
  "id",
  "title",
  "detail",
  "state",
  "taskId",
  "taskKey",
  "roleId",
] as const;

function foundItem(value: unknown): FoundItem | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const kind: unknown = Reflect.get(value, "kind");
  if (kind !== "task" && kind !== "mail") return undefined;
  const fields = itemText.map((name): unknown => Reflect.get(value, name));
  const [projectId, id, title, detail, state, taskId, taskKey, roleId] = fields;
  if (
    typeof projectId !== "string" ||
    typeof id !== "string" ||
    typeof title !== "string"
  )
    return undefined;
  const text = (field: unknown) => (typeof field === "string" ? field : null);
  return {
    kind,
    projectId,
    id,
    title,
    detail: text(detail),
    state: text(state),
    taskId: text(taskId),
    taskKey: text(taskKey),
    roleId: text(roleId),
  };
}

/** What this device kept; anything else in storage is ignored. */
export function parseRecent(raw: unknown): RecentItem[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .flatMap((value: unknown): RecentItem[] => {
      if (typeof value !== "object" || value === null) return [];
      const id: unknown = Reflect.get(value, "id");
      const target: unknown = Reflect.get(value, "target");
      const at: unknown = Reflect.get(value, "at");
      if (typeof id !== "string" || !isTarget(target) || typeof at !== "number")
        return [];
      const item = foundItem(Reflect.get(value, "item"));
      return [{ id: id as ActionId, target, at, ...(item ? { item } : {}) }];
    })
    .slice(0, recentKept);
}

export function readRecent(): RecentItem[] {
  try {
    const raw = localStorage.getItem(recentKey);
    return raw ? parseRecent(JSON.parse(raw)) : [];
  } catch {
    // Storage can be unavailable in the webview or browser.
    return [];
  }
}

export function writeRecent(list: readonly RecentItem[]): void {
  try {
    if (list.length === 0) localStorage.removeItem(recentKey);
    else localStorage.setItem(recentKey, JSON.stringify(list));
  } catch {
    // The list still applies to this window.
  }
}
