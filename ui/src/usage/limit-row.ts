// Presentation only. The readings and restrictions come from usage.limits.
import { quotaRemaining } from "../i18n/quota";
import { needsSignIn } from "./refresh";
import { windowGroup, type LimitWindow } from "./texts";
import type { LimitsAccount } from "./usage-source";

export const limitPeriods = ["week", "five_hour"] as const;
export type LimitPeriod = (typeof limitPeriods)[number];

export function shownWindows(account: LimitsAccount): readonly LimitWindow[] {
  const { reading } = account;
  return !account.home && !needsSignIn(account) && "windows" in reading
    ? reading.windows
    : [];
}

export function remainingOf(window: LimitWindow): number | null {
  if (window.state !== "current") return null;
  // A Qwen CLI quota error has no measured window. Keep its words without a bar.
  if (window.used_percent === null) {
    return window.reached && window.name !== "quota" ? 0 : null;
  }
  return quotaRemaining(window.used_percent, window.reached);
}

export function isModelLimit(window: LimitWindow): boolean {
  return (
    !windowGroup(window.name) &&
    (Boolean(window.model) || window.name.startsWith("seven_day_scoped."))
  );
}

export function isSummaryWindow(window: LimitWindow): boolean {
  return (
    (window.class === "week" || window.class === "five_hour") &&
    !isModelLimit(window)
  );
}

export function isExhausted(window: LimitWindow): boolean {
  return (
    window.state === "current" && (window.reached || remainingOf(window) === 0)
  );
}

export const limitReset = (window: LimitWindow): string | null =>
  window.ends_by === "none" ? null : window.ends_at;

export const limitReasons = (account: LimitsAccount) =>
  account.pace?.reasons ?? [];

function stopsStarts(reason: ReturnType<typeof limitReasons>[number]) {
  return (
    !reason.some_models &&
    (reason.reason === "no_room" ||
      reason.reason === "reserve_reached" ||
      reason.reason === "new_worker_room")
  );
}

function latestKnown(ends: readonly (string | null)[]): string | null {
  let latest: string | null = null;
  for (const end of ends) {
    if (!end) return null;
    if (!latest || Date.parse(end) > Date.parse(latest)) latest = end;
  }
  return latest;
}

export function accountAvailability(account: LimitsAccount) {
  const windows = shownWindows(account);
  const common = windows.filter(
    (window) => !isModelLimit(window) && !windowGroup(window.name),
  );
  const spent = common.filter(isExhausted);
  const stops = limitReasons(account).filter(stopsStarts);
  const gate = account.ceiling?.gate;
  const ceiling = gate?.state === "at" ? gate : undefined;
  const windowsStopped = new Set([
    ...spent.map(({ name }) => name),
    ...stops.map(({ window }) => window),
    ...(ceiling?.window ? [ceiling.window] : []),
  ]);
  const ends = [
    ...spent.map(limitReset),
    ...stops.map(({ until }) => until),
    ...(ceiling ? [ceiling.resets_at] : []),
  ];
  const signIn = needsSignIn(account);
  const blocked = Boolean(account.home || signIn || ends.length);
  let lowestRemaining: number | null = null;
  for (const window of common) {
    const left = remainingOf(window);
    if (left !== null && (lowestRemaining === null || left < lowestRemaining))
      lowestRemaining = left;
  }
  return {
    blocked,
    signIn,
    exhausted: spent.length > 0,
    windowsStopped,
    until: account.home || signIn ? null : latestKnown(ends),
    known: windows.some(
      (window) => remainingOf(window) !== null || isExhausted(window),
    ),
    lowestRemaining,
  };
}

export type AccountAvailability = ReturnType<typeof accountAvailability>;

export function tighterModels(
  windows: readonly LimitWindow[],
  common: LimitWindow,
  availability: AccountAvailability,
): LimitWindow[] {
  const left = remainingOf(common);
  if (availability.blocked || left === null || left === 0) return [];
  return windows.filter((window) => {
    if (window.class !== common.class || !isModelLimit(window)) return false;
    const modelLeft = remainingOf(window);
    return modelLeft !== null && modelLeft < left;
  });
}
