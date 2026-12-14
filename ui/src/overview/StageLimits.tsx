// ADE-201 concept «stage»: «Лимиты проекта» as one row per account, the most
// used account first, a ring per window with its percent inside, and the reset
// as a short relative time («через 1 ч 35 мин»); the exact time stays in the
// ring's tooltip. Only the `?concept=stage` flag shows it (LimitsCard.tsx).
import { For, Show, createMemo, createUniqueId } from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import { strings } from "../strings";
import {
  classWindow,
  readingText,
  rowWindow,
  windowName,
  windowView,
  type LimitWindow,
} from "../usage/texts";
import type { LimitsAccount, LimitsWatch } from "../usage/usage-source";
import { usageTone } from "./parts";

const usage = strings.usage;
const windows = ["five_hour", "week"] as const;
const minute = 60_000;

function accountWindows(account: LimitsAccount): LimitWindow[] {
  const reading = account.reading;
  const main = windows
    .map((name) => classWindow(reading, name))
    .filter((window) => window !== null);
  const headline = rowWindow(reading);
  return main.length > 0 ? main : headline ? [headline] : [];
}

/** How close the account is to a stop: a spent window first, then the most used. */
function pressure(account: LimitsAccount): number {
  return accountWindows(account).reduce((worst, window) => {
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

const relative = new Intl.RelativeTimeFormat(strings.locale, {
  style: "short",
  numeric: "always",
});

function unit(value: number, name: "minute" | "hour"): string {
  return new Intl.NumberFormat(strings.locale, {
    style: "unit",
    unit: name,
    unitDisplay: "short",
  }).format(value);
}

/** «через 25 мин.», «через 1 ч 35 мин», «через 2 дн. 4 ч», «через 5 дн.». */
function resetIn(iso: string, now: number): string | null {
  const minutes = Math.round((Date.parse(iso) - now) / minute);
  if (!Number.isFinite(minutes) || minutes <= 0) return null;
  if (minutes < 60) return relative.format(minutes, "minute");
  if (minutes < 24 * 60) {
    const hours = Math.floor(minutes / 60);
    const rest = minutes % 60;
    const head = relative.format(hours, "hour");
    return rest >= 5 ? `${head} ${unit(rest, "minute")}` : head;
  }
  const days = Math.floor(minutes / (24 * 60));
  const hours = Math.round((minutes % (24 * 60)) / 60);
  const head = relative.format(days, "day");
  return days < 3 && hours >= 1 ? `${head} ${unit(hours, "hour")}` : head;
}

function Ring(props: { window: LimitWindow; among: readonly LimitWindow[] }) {
  const gradient = createUniqueId();
  const view = createMemo(() => windowView(props.window));
  const percent = () => view().percent;
  const name = () => windowName(props.window, props.among);
  const below = () => {
    const ends = props.window.ends_at;
    const relativeReset =
      ends !== null && props.window.ends_by === "reset" && percent() !== null
        ? resetIn(ends, Date.now())
        : null;
    return view().note ?? relativeReset ?? view().end;
  };
  const tooltip = () =>
    usage.list(
      [
        name(),
        percent() === null ? null : strings.percentOf(percent() ?? 0),
        view().note,
        view().end,
      ].filter((part) => part !== null),
    );
  const filled = () => Math.max(0, Math.min(100, percent() ?? 0));
  return (
    <div
      class="stage-ring"
      data-tone={percent() === null ? "none" : usageTone(percent() ?? 0)}
      title={tooltip()}
    >
      <span class="stage-ring-dial">
        <svg viewBox="0 0 40 40" aria-hidden="true">
          <defs>
            <linearGradient id={gradient} x1="0" y1="0" x2="1" y2="1">
              <stop offset="0" class="stage-ring-stop-start" />
              <stop offset="1" class="stage-ring-stop-end" />
            </linearGradient>
          </defs>
          <circle class="stage-ring-track" cx="20" cy="20" r="16.5" />
          <Show when={filled() > 0}>
            <circle
              class="stage-ring-fill"
              cx="20"
              cy="20"
              r="16.5"
              pathLength="100"
              stroke={`url(#${gradient})`}
              stroke-dasharray={`${String(filled())} 100`}
            />
          </Show>
        </svg>
        <span class="stage-ring-value">
          {percent() === null ? "—" : strings.percentOf(percent() ?? 0)}
        </span>
      </span>
      <span class="stage-ring-name">{name()}</span>
      <Show when={below()}>
        {(line) => <span class="stage-ring-reset">{line()}</span>}
      </Show>
    </div>
  );
}

export function StageAccountRow(props: {
  account: LimitsAccount;
  watch: LimitsWatch;
}) {
  const readings = createMemo(() =>
    props.watch.reading(props.account.account_id)
      ? []
      : accountWindows(props.account),
  );
  const status = () =>
    props.watch.reading(props.account.account_id)
      ? usage.limits.reading
      : (readingText(props.account.reading)?.text ?? usage.limits.noWindow);
  return (
    <li class="ov-limit stage-limit" data-account={props.account.account_id}>
      <span class="stage-limit-who">
        <ClientMark client={props.account.client} />
        <span class="ov-limit-name" translate="no" title={props.account.label}>
          {props.account.label}
        </span>
      </span>
      <Show
        when={readings().length > 0}
        fallback={<span class="ov-limit-text muted">{status()}</span>}
      >
        <div class="stage-rings">
          <For each={readings()}>
            {(window) => <Ring window={window} among={readings()} />}
          </For>
        </div>
      </Show>
    </li>
  );
}
