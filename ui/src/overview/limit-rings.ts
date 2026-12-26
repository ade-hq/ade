// «Лимиты проекта» as the owner chose it in ADE-201 (round 4, brought in by
// ADE-206): the accounts agents run on now before the others (ADE-698), the
// one nearest a stop first in each part, one ring per window coloured
// by how close it is to the limit, and the time left to the window's reset
// on one line. The card draws them (LimitsCard.tsx, LimitRing.tsx); these are
// the rules it draws by.
import { runsByHand } from "../data/projects-source";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  classWindow,
  rowWindow,
  windowName,
  windowView,
  type LimitWindow,
} from "../usage/texts";
import type { LimitsAccount } from "../usage/usage-source";

const windows = ["five_hour", "week"] as const;
const minute = 60_000;

/** The windows an account's row shows: its 5 h and week, else its headline. */
export function accountWindows(
  reading: LimitsAccount["reading"],
): LimitWindow[] {
  const main = windows
    .map((name) => classWindow(reading, name))
    .filter((window) => window !== null);
  if (main.length > 0) return main;
  const headline = rowWindow(reading);
  return headline ? [headline] : [];
}

/** A spent current window above all, then its percent; -1 for an unknown one. */
function windowPressure(window: LimitWindow): number {
  if (window.state !== "current") return -1;
  return window.reached ? 1000 : (window.used_percent ?? -1);
}

/** The window an account would stop at first; null when nothing current is known. */
export function worstWindow(account: LimitsAccount): LimitWindow | null {
  return accountWindows(account.reading).reduce<LimitWindow | null>(
    (worst, window) =>
      windowPressure(window) > (worst ? windowPressure(worst) : -1)
        ? window
        : worst,
    null,
  );
}

/**
 * How close an account is to a stop: a spent current window above all, then
 * the highest percent of a current one; -1 when nothing current is known.
 */
export function pressure(account: LimitsAccount): number {
  const worst = worstWindow(account);
  return worst ? windowPressure(worst) : -1;
}

/** Whose agents count for the order of the accounts. */
export interface AgentsOf {
  projectId: string;
  /** All tabs of the project, for the sessions started by hand. */
  terminals?: readonly Common_Terminal[] | undefined;
}

/** The accounts of the live sessions started by hand, as their tabs name them. */
function handAccounts(terminals: readonly Common_Terminal[]): string[] {
  return terminals
    .filter(runsByHand)
    .flatMap(({ hand_session }) => hand_session?.account_id ?? []);
}

/**
 * The accounts a project shows of those the core answered with, in the core's
 * order: the ones `linked` to it, and those its live sessions started by hand
 * run on, linked or not. The agent works there all the same (ADE-812).
 */
export function shownAccounts(
  accounts: readonly LimitsAccount[],
  linked: readonly LimitsAccount[],
  terminals: readonly Common_Terminal[] = [],
): LimitsAccount[] {
  const byHand = new Set(handAccounts(terminals));
  return accounts.filter(
    (account) => linked.includes(account) || byHand.has(account.account_id),
  );
}

/**
 * The accounts agents of the project run on now. For a role the core says so
 * itself: `bound` is the account of its live tab's present generation, at a
 * limit or waiting for the owner too (usage.md 2.4). A session started by hand
 * has no role, and its tab names the account.
 */
export function runningAccounts(
  accounts: readonly LimitsAccount[],
  { projectId, terminals = [] }: AgentsOf,
): ReadonlySet<string> {
  const bound = accounts.filter(({ projects }) =>
    projects.some(
      ({ project_id, relations }) =>
        project_id === projectId && relations.includes("bound"),
    ),
  );
  return new Set([
    ...bound.map(({ account_id }) => account_id),
    ...handAccounts(terminals),
  ]);
}

/**
 * The accounts agents run on now before the others, and in each part the one
 * nearest a stop first; equal ones keep their order.
 */
export function worstFirst(
  accounts: readonly LimitsAccount[],
  agents?: AgentsOf,
): LimitsAccount[] {
  const running = agents ? runningAccounts(accounts, agents) : new Set();
  return accounts
    .map((account, index) => ({
      account,
      index,
      runs: Number(running.has(account.account_id)),
      score: pressure(account),
    }))
    .sort((a, b) => b.runs - a.runs || b.score - a.score || a.index - b.index)
    .map((entry) => entry.account);
}

export type RingLevel = "calm" | "warn" | "danger" | "none";

/** Green below 70 %, amber from 70 %, red from 90 % or once spent. */
export function ringLevel(reached: boolean, percent: number | null): RingLevel {
  if (reached) return "danger";
  if (percent === null) return "none";
  if (percent >= 90) return "danger";
  return percent >= 70 ? "warn" : "calm";
}

/**
 * The time left to a reset, short and on one line: «25 мин», «2 ч 50 мин»,
 * «2 дн. 4 ч», «5 дн.», every space a no-break one. Null once the time has
 * come or when it cannot be read.
 */
export function untilReset(
  iso: string,
  now: number,
  locale: string = strings.locale,
): string | null {
  const minutes = Math.round((Date.parse(iso) - now) / minute);
  if (!Number.isFinite(minutes) || minutes <= 0) return null;
  const unit = (value: number, name: "minute" | "hour" | "day") =>
    new Intl.NumberFormat(locale, {
      style: "unit",
      unit: name,
      unitDisplay: "short",
    }).format(value);
  let text: string;
  if (minutes < 60) text = unit(minutes, "minute");
  else if (minutes < 24 * 60) {
    const hours = Math.floor(minutes / 60);
    const rest = minutes % 60;
    // A few minutes over the hour are not worth the width.
    text =
      rest >= 5
        ? `${unit(hours, "hour")} ${unit(rest, "minute")}`
        : unit(hours, "hour");
  } else {
    const hours = Math.round(minutes / 60);
    const days = Math.floor(hours / 24);
    const rest = hours % 24;
    // Under three days the hours still matter; beyond, the nearest day.
    text =
      hours < 72
        ? rest >= 1
          ? `${unit(days, "day")} ${unit(rest, "hour")}`
          : unit(days, "day")
        : unit(Math.round(hours / 24), "day");
  }
  return text.replace(/\s/g, " ");
}

/** What a ring shows of one limit window (LimitRing.tsx). */
export interface Ring {
  name: string;
  percent: number | null;
  reached: boolean;
  /** When the window resets, if it resets at a known time. */
  resetsAt: string | null;
  /** The window's state in words: «исчерпан», «окно сброшено в 14:00»… */
  note: string | null;
  /** The reset in words: «сброс 14:00», «сброс не позже 14:00». */
  end: string | null;
}

/** One window of an account's row as its ring. */
export function windowRing(
  window: LimitWindow,
  among: readonly LimitWindow[],
): Ring {
  const view = windowView(window);
  return {
    name: windowName(window, among),
    percent: view.percent,
    reached: window.reached,
    resetsAt:
      window.ends_by === "reset" && window.state === "current"
        ? window.ends_at
        : null,
    note: view.note,
    end: view.end,
  };
}

/** The time left to the reset, or the window's own words. */
export interface RingLine {
  kind: "left" | "words";
  text: string;
}

/**
 * The line under a ring's name. A window that can still be used shows the
 * time left to its reset alone. Any other shows its words with the reset
 * beside them («исчерпан, сброс 14:00»), so a spent window never reads like
 * a busy one that is still open.
 */
export function ringLine(
  ring: Pick<Ring, "percent" | "resetsAt" | "note" | "end">,
  now: number,
  locale: string = strings.locale,
): RingLine | null {
  const left =
    ring.note === null && ring.percent !== null && ring.resetsAt !== null
      ? untilReset(ring.resetsAt, now, locale)
      : null;
  if (left !== null) return { kind: "left", text: left };
  const words = [ring.note, ring.end].filter((part) => part !== null);
  return words.length > 0
    ? { kind: "words", text: strings.usage.list(words) }
    : null;
}
