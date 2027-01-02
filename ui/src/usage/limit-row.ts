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

type LimitReason = ReturnType<typeof limitReasons>[number];

function stopsStarts({ reason }: LimitReason) {
  return (
    reason === "no_room" ||
    reason === "reserve_reached" ||
    reason === "new_worker_room"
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

function windowAvailability(
  windows: readonly LimitWindow[],
  stops: readonly LimitReason[],
) {
  const spent = windows.filter(isExhausted);
  let remaining: number | null = null;
  for (const window of windows) {
    const left = remainingOf(window);
    if (left !== null) remaining = Math.min(remaining ?? left, left);
  }
  return {
    exhausted: spent.length > 0,
    remaining,
    stopped: [
      ...spent.map(({ name }) => name),
      ...stops.map(({ window }) => window),
    ],
    ends: [...spent.map(limitReset), ...stops.map(({ until }) => until)],
  };
}

export function accountAvailability(account: LimitsAccount) {
  const windows = shownWindows(account);
  const commonWindows: LimitWindow[] = [];
  const windowsByGroup = new Map<string, LimitWindow[]>();
  for (const window of windows) {
    if (isModelLimit(window)) continue;
    const group = windowGroup(window.name);
    if (!group) {
      commonWindows.push(window);
      continue;
    }
    const existing = windowsByGroup.get(group);
    if (existing) existing.push(window);
    else windowsByGroup.set(group, [window]);
  }
  const stops = limitReasons(account).filter(stopsStarts);
  const common = windowAvailability(
    commonWindows,
    stops.filter(({ some_models }) => !some_models),
  );
  const groups = Array.from(windowsByGroup, ([group, groupWindows]) =>
    windowAvailability(
      groupWindows,
      stops.filter(
        ({ some_models, window }) =>
          some_models && windowGroup(window) === group,
      ),
    ),
  );
  const availableGroups = groups.filter(({ ends }) => !ends.length);
  const groupsBlocked = groups.length > 0 && availableGroups.length === 0;
  const knownGroupRemaining = availableGroups.flatMap(({ remaining }) =>
    remaining === null ? [] : [remaining],
  );
  // Work can take whichever model group still has the most room.
  const groupRemaining =
    knownGroupRemaining.length > 0 &&
    knownGroupRemaining.length === availableGroups.length
      ? Math.max(...knownGroupRemaining)
      : null;
  const firstGroupEnd = groupsBlocked
    ? (groups
        .map(({ ends }) => latestKnown(ends))
        .filter((end) => end !== null)
        .sort((a, b) => Date.parse(a) - Date.parse(b))[0] ?? null)
    : null;
  const gate = account.ceiling?.gate;
  const ceiling = gate?.state === "at" ? gate : undefined;
  const windowsStopped = new Set([
    ...common.stopped,
    ...groups.flatMap(({ stopped }) => stopped),
    ...(ceiling?.window ? [ceiling.window] : []),
  ]);
  const ends = [
    ...common.ends,
    ...(groupsBlocked ? [firstGroupEnd] : []),
    ...(ceiling ? [ceiling.resets_at] : []),
  ];
  const signIn = needsSignIn(account);
  const blocked = Boolean(account.home || signIn || ends.length);
  return {
    blocked,
    signIn,
    exhausted:
      common.exhausted ||
      (groupsBlocked && groups.every(({ exhausted }) => exhausted)),
    someGroupsBlocked:
      availableGroups.length > 0 && availableGroups.length < groups.length,
    windowsStopped,
    until: account.home || signIn ? null : latestKnown(ends),
    known: windows.some(
      (window) => remainingOf(window) !== null || isExhausted(window),
    ),
    lowestRemaining:
      common.remaining === null
        ? groupRemaining
        : Math.min(common.remaining, groupRemaining ?? common.remaining),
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
