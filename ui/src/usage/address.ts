// The address of «Лимиты» and «Ресурсы» beside `?section=`: the part of
// «Ресурсы», the project scope, the period and the dimension
// (docs/contracts/usage.md 6.1). Switching one replaces the entry, so back
// leaves the section as it does elsewhere; a reload finds the same view.
import { createSignal, onSettled, type Accessor } from "solid-js";
import type { ModelsArgs, SpendArgs } from "./usage-source";

export const resourceParts = ["spend", "models", "load"] as const;
export type ResourcePart = (typeof resourceParts)[number];
export const periods = ["24h", "7d", "30d"] as const;
export type Period = ModelsArgs["period"];
export const dimensions = ["project", "account", "model", "role"] as const;
export type Dimension = SpendArgs["by"];
export const breakdowns = [
  "project",
  "account",
  "matrix",
  "model",
  "task-kind",
  "role",
] as const;
export type SpendBreakdown = (typeof breakdowns)[number];

export const defaultPeriod: Period = "7d";

export interface UsagePlace {
  part: ResourcePart;
  /** The project the view is narrowed to; null for all of them. */
  scope: string | null;
  period: Period;
  month?: string;
  /** Null when the address names none: the view has its own default. */
  by: SpendBreakdown | null;
}

const params = { part: "view", scope: "scope", period: "period", by: "by" };

/** A legacy Spend link keeps its question when the section moves. */
export function moveLegacySpend(url: URL): boolean {
  const query = url.searchParams;
  const section = query.get("section");
  const part = query.get(params.part);
  if (
    (section !== "resources" && section !== "spend") ||
    (part !== null && part !== "spend")
  )
    return false;
  query.set("section", "limits");
  query.delete(params.part);
  return true;
}

/** The rail points to Models so it is distinct from a saved bare Spend link. */
export function setUsageLanding(url: URL, section: string): void {
  dropUsageParams(url);
  if (section === "resources") url.searchParams.set(params.part, "models");
}

/** Other sections have no use for them. */
export function dropUsageParams(url: URL): void {
  for (const name of Object.values(params)) url.searchParams.delete(name);
}

function known<T extends string>(
  values: readonly T[],
  value: string | null,
): T | null {
  return values.find((item) => item === value) ?? null;
}

export function readUsagePlace(search: string): UsagePlace {
  const query = new URLSearchParams(search);
  const period = query.get(params.period);
  return {
    part: known(resourceParts, query.get(params.part)) ?? "spend",
    scope: query.get(params.scope) || null,
    period: known(periods, period) ?? defaultPeriod,
    ...(period !== null && isCalendarMonth(period) ? { month: period } : {}),
    by: known(breakdowns, query.get(params.by)),
  };
}

/** Writes the place into the address; what equals its default is left out. */
export function writeUsagePlace(url: URL, place: UsagePlace): void {
  const set = (name: string, value: string | null) => {
    if (value === null) url.searchParams.delete(name);
    else url.searchParams.set(name, value);
  };
  set(params.part, place.part === "spend" ? null : place.part);
  set(params.scope, place.scope);
  set(
    params.period,
    place.month ?? (place.period === defaultPeriod ? null : place.period),
  );
  set(params.by, place.by);
}

const retentionMs = 400 * 24 * 3_600_000;
const hourMs = 3_600_000;

export function isCalendarMonth(value: string): boolean {
  return /^(?!0000)\d{4}-(0[1-9]|1[0-2])$/.test(value);
}

export function calendarMonths(
  now: number,
  keyOf: (date: Date) => string = (date) => date.toISOString().slice(0, 7),
): string[] {
  const month = new Date(`${keyOf(new Date(now))}-01T00:00:00Z`);
  const oldest = keyOf(new Date(retainedUsageHour(now)));
  const months: string[] = [];
  for (;;) {
    const key = month.toISOString().slice(0, 7);
    months.push(key);
    if (key === oldest) return months;
    month.setUTCMonth(month.getUTCMonth() - 1);
  }
}

export function retainedUsageHour(now: number): number {
  return Math.ceil((now - retentionMs) / hourMs) * hourMs;
}

/**
 * The dimensions a view offers and the one it opens on: within a scope there
 * is nothing to split by project, and one agent's project has one role.
 */
export function dimensionsIn(
  scope: string | null,
  single: boolean,
): { offered: readonly Dimension[]; initial: Dimension } {
  if (scope === null) return { offered: dimensions, initial: "project" };
  return {
    offered: dimensions.filter((dimension) => dimension !== "project"),
    initial: single ? "model" : "role",
  };
}

/** A link into «Лимиты» or a part of «Ресурсы», as the overview's cards have. */
export function usageHref(
  section: "limits" | "resources",
  place: Partial<UsagePlace> = {},
): string {
  const url = new URL(location.href);
  url.searchParams.set("section", section);
  url.searchParams.delete("settings");
  writeUsagePlace(url, {
    part: "spend",
    scope: null,
    period: defaultPeriod,
    by: null,
    ...place,
  });
  url.hash = "";
  return url.pathname + url.search;
}

export function createUsagePlace(): {
  place: Accessor<UsagePlace>;
  change: (next: Partial<UsagePlace>) => void;
} {
  const [place, setPlace] = createSignal(readUsagePlace(location.search));
  onSettled(() => {
    const sync = () => setPlace(readUsagePlace(location.search));
    window.addEventListener("popstate", sync);
    return () => window.removeEventListener("popstate", sync);
  });
  return {
    place,
    change(next) {
      const changed = { ...readUsagePlace(location.search), ...next };
      const url = new URL(location.href);
      writeUsagePlace(url, changed);
      history.replaceState(history.state, "", url);
      setPlace(changed);
    },
  };
}
