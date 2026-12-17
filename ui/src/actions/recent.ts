// The palette's «Недавние», kept on this device (ADE-281): up to 20 of what
// the owner opened or ran, newest first, six shown. Titles are read live
// when the list is drawn; an item whose target is gone is not drawn.
import type { ActionId, Target } from "./types";

export interface RecentItem {
  id: ActionId;
  target: Target;
  /** When it was opened or run, in milliseconds. */
  at: number;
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

/** What this device kept; anything else in storage is ignored. */
export function parseRecent(raw: unknown): RecentItem[] {
  if (!Array.isArray(raw)) return [];
  return raw
    .flatMap((value: unknown): RecentItem[] => {
      if (typeof value !== "object" || value === null) return [];
      const id: unknown = Reflect.get(value, "id");
      const target: unknown = Reflect.get(value, "target");
      const at: unknown = Reflect.get(value, "at");
      return typeof id === "string" &&
        isTarget(target) &&
        typeof at === "number"
        ? [{ id: id as ActionId, target, at }]
        : [];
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
