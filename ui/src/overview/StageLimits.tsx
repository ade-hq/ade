// ADE-201 concept «stage»: «Лимиты проекта» as one row per account, the most
// used account first, a ring per window coloured by how close it is to the
// limit, and the time left to its reset («2 ч 50 мин»); the exact time stays in
// the tooltip and for screen readers. Only the `?concept=stage` flag shows it
// (LimitsCard.tsx).
import { For, Show, createMemo } from "solid-js";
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

function unit(value: number, name: "minute" | "hour" | "day"): string {
  return new Intl.NumberFormat(strings.locale, {
    style: "unit",
    unit: name,
    unitDisplay: "short",
  }).format(value);
}

/** «25 мин», «2 ч 50 мин», «2 дн. 4 ч», «5 дн.», with no line break inside. */
function untilReset(iso: string, now: number): string | null {
  const minutes = Math.round((Date.parse(iso) - now) / minute);
  if (!Number.isFinite(minutes) || minutes <= 0) return null;
  let text: string;
  if (minutes < 60) text = unit(minutes, "minute");
  else if (minutes < 24 * 60) {
    const hours = Math.floor(minutes / 60);
    const rest = minutes % 60;
    text =
      rest >= 5
        ? `${unit(hours, "hour")} ${unit(rest, "minute")}`
        : unit(hours, "hour");
  } else {
    const days = Math.floor(minutes / (24 * 60));
    const hours = Math.round((minutes % (24 * 60)) / 60);
    text =
      days < 3 && hours >= 1
        ? `${unit(days, "day")} ${unit(hours, "hour")}`
        : unit(days, "day");
  }
  return text.replace(/\s/g, "\u00a0");
}

type Level = "calm" | "warn" | "danger" | "none";

/** Calm below 70 %, amber from 70 %, red from 90 % or once spent. */
function level(window: LimitWindow, percent: number | null): Level {
  if (window.reached) return "danger";
  if (percent === null) return "none";
  if (percent >= 90) return "danger";
  return percent >= 70 ? "warn" : "calm";
}

/** ADE's own reset mark: a circle that turns back on itself. */
function ResetGlyph() {
  return (
    <svg
      class="stage-ring-glyph"
      viewBox="0 0 16 16"
      aria-hidden="true"
      fill="none"
      stroke="currentColor"
      stroke-width="1.6"
      stroke-linecap="round"
      stroke-linejoin="round"
    >
      <path d="M13 8a5 5 0 1 1-1.46-3.54" />
      <path d="M13 2.5v3h-3" />
    </svg>
  );
}

function Ring(props: { window: LimitWindow; among: readonly LimitWindow[] }) {
  const view = createMemo(() => windowView(props.window));
  const percent = () => view().percent;
  const name = () => windowName(props.window, props.among);
  // The time left to the reset when the window resets; otherwise the view's
  // own words («исчерпан», «не позже 14:00»…).
  const left = () => {
    const ends = props.window.ends_at;
    return view().note === null &&
      ends !== null &&
      props.window.ends_by === "reset" &&
      percent() !== null
      ? untilReset(ends, Date.now())
      : null;
  };
  const words = () => view().note ?? view().end;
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
      data-level={level(props.window, percent())}
      title={tooltip()}
    >
      <span class="stage-ring-dial">
        <svg viewBox="0 0 44 44" aria-hidden="true">
          <circle class="stage-ring-track" cx="22" cy="22" r="18.5" />
          <Show when={filled() > 0}>
            <circle
              class="stage-ring-fill"
              cx="22"
              cy="22"
              r="18.5"
              pathLength="100"
              stroke-dasharray={`${String(filled())} 100`}
            />
          </Show>
        </svg>
        <span class="stage-ring-value">
          {percent() === null ? "—" : strings.percentOf(percent() ?? 0)}
        </span>
      </span>
      <span class="stage-ring-name">{name()}</span>
      <Show
        when={left()}
        fallback={
          <Show when={words()}>
            {(line) => <span class="stage-ring-note">{line()}</span>}
          </Show>
        }
      >
        {(time) => (
          <span class="stage-ring-reset">
            <ResetGlyph />
            <span aria-hidden="true">{time()}</span>
            <span class="visually-hidden">{view().end ?? ""}</span>
          </span>
        )}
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
