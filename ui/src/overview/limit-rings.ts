// «Лимиты проекта» as the owner chose it in ADE-201 (round 4, brought in by
// ADE-206): the account nearest a stop first, one ring per window coloured
// by how close it is to the limit, and the time left to the window's reset
// on one line. The card draws them (LimitsCard.tsx, LimitRing.tsx); these are
// the rules it draws by.
import { strings } from "../strings";
import { classWindow, rowWindow, type LimitWindow } from "../usage/texts";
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

/**
 * How close an account is to a stop: a spent current window above all, then
 * the highest percent of a current one; -1 when nothing current is known.
 */
export function pressure(account: LimitsAccount): number {
  return accountWindows(account.reading).reduce((worst, window) => {
    if (window.state !== "current") return worst;
    const value = window.reached ? 1000 : (window.used_percent ?? -1);
    return Math.max(worst, value);
  }, -1);
}

/** The accounts, the one nearest a stop first; equal ones keep their order. */
export function worstFirst(
  accounts: readonly LimitsAccount[],
): LimitsAccount[] {
  return accounts
    .map((account, index) => ({ account, index, score: pressure(account) }))
    .sort((a, b) => b.score - a.score || a.index - b.index)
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
