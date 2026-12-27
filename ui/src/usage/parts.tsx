// Pieces «Лимиты», «Расход» and «Модели» share: the switches, a window's bar,
// the token kinds, the price with its source, and what stands in for a result
// that is not there.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  onSettled,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { quotaRemaining, quotaTone } from "../i18n/quota";
import { Bar } from "../overview/parts";
import { ChevronDown } from "../shell/icons";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { usageHref, type ResourcePart, type UsagePlace } from "./address";
import { Forecast } from "./Forecast";
import {
  coverageTexts,
  missingLaunches,
  nameCut,
  priceShort,
  priceText,
  rateTexts,
  sharedStarts,
  windowView,
  type Equivalent,
  type LimitWindow,
  type Reading,
  type Tokens,
} from "./texts";
import type {
  Rate,
  SpendResult,
  UsageProblem,
  UsageWatch,
} from "./usage-source";
import "./usage.css";

const text = strings.usage;

/** Rows a phone shows before «Ещё N». */
export const firstRows = 5;

/** A table where its columns fit, a list of rows on narrower windows. */
export function createTableWidth(): () => boolean {
  const media = window.matchMedia("(min-width: 60rem)");
  const [wide, setWide] = createSignal(media.matches);
  const change = () => setWide(media.matches);
  media.addEventListener("change", change);
  onCleanup(() => media.removeEventListener("change", change));
  return wide;
}

/** «устарело» beside the numbers of a reading the core calls stale. */
export function StaleChip(props: { reading: Reading }) {
  return (
    <Show when={props.reading.state === "stale"}>
      <span class="usage-chip">{text.limits.stale}</span>
    </Show>
  );
}

/** A choice of one of a few values. */
export function Choice<T extends string>(props: {
  label: string;
  options: readonly { id: T; label: string; disabled?: boolean }[];
  value: T;
  onChange: (id: T) => void;
  scroll?: boolean;
}) {
  let row: HTMLDivElement | undefined;
  if (props.scroll) {
    onSettled(() => {
      if (!row || row.scrollWidth <= row.clientWidth) return;
      const selected = row.querySelector('[aria-pressed="true"]');
      if (!selected) return;
      const item = selected.getBoundingClientRect();
      const bounds = row.getBoundingClientRect();
      row.scrollLeft +=
        Math.min(0, item.left - bounds.left) +
        Math.max(0, item.right - bounds.right);
    });
  }
  return (
    <div
      class={
        props.scroll
          ? "segmented usage-choice usage-resource-choice"
          : "segmented usage-choice"
      }
      role="group"
      aria-label={props.label}
      ref={(element) => {
        row = element;
      }}
    >
      <For each={props.options}>
        {(option) => (
          <button
            type="button"
            disabled={option.disabled}
            aria-pressed={props.value === option.id ? "true" : "false"}
            onClick={() => props.onChange(option.id)}
          >
            {option.label}
          </button>
        )}
      </For>
    </div>
  );
}

export function ResourceChoice(props: {
  value: ResourcePart;
  onChange: (part: ResourcePart) => void;
}) {
  return (
    <Choice
      label={text.partsLabel}
      options={(["models", "load"] as const).map((id) => ({
        id,
        label: text.parts[id],
      }))}
      value={props.value}
      onChange={props.onChange}
      scroll
    />
  );
}

/** The project a view is narrowed to, and the way back to all of them. */
export function ScopeBar(props: {
  section: "limits" | "resources";
  part?: ResourcePart;
  place?: UsagePlace;
  name: string;
}) {
  const href = () =>
    usageHref(props.section, {
      ...props.place,
      part: props.part ?? props.place?.part ?? "spend",
      scope: null,
    });
  return (
    <p class="usage-scope">
      <span class="muted">{text.scope}</span>{" "}
      <span class="usage-scope-name" title={props.name}>
        {props.name}
      </span>
      <a
        class="ov-link"
        href={href()}
        onClick={(event) => followInApp(event, href())}
      >
        {text.allProjects}
      </a>
    </p>
  );
}

/** A problem in place of the result, with what can be done about it. */
export function Problem(props: {
  problem: UsageProblem;
  /** A shorter period or a project makes a result too large for a frame fit. */
  narrow?: boolean;
  onRetry: () => void;
}) {
  return (
    <div class="usage-problem" role="alert">
      <p>
        {text.problems[props.problem]}
        <Show when={props.problem === "too_large" && props.narrow}>
          {": "}
          {text.narrow}
        </Show>
      </p>
      <Show
        when={
          props.problem === "failed" ||
          props.problem === "unsupported" ||
          props.problem === "older_core"
        }
      >
        <button type="button" class="ov-button" onClick={() => props.onRetry()}>
          {text.retry}
        </button>
      </Show>
    </div>
  );
}

/** The result, or why there is none yet. */
export function Answer<T>(props: {
  watch: UsageWatch<T>;
  narrow?: boolean;
  children: (result: () => T) => JSX.Element;
}) {
  return (
    <Show
      when={props.watch.problem()}
      fallback={
        <Show
          when={props.watch.result() as NonNullable<T> | undefined}
          fallback={
            <p class="muted" role="status">
              {text.loading}
            </p>
          }
        >
          {(result) => (
            <div
              class="usage-answer"
              aria-busy={props.watch.pending() ? "true" : "false"}
            >
              {props.children(result)}
            </div>
          )}
        </Show>
      }
    >
      {(problem) => (
        <Problem
          problem={problem()}
          narrow={props.narrow}
          onRetry={props.watch.retry}
        />
      )}
    </Show>
  );
}

/** A line that opens what is under it: «Без привязки», «Не записано»… */
export function Fold(props: {
  label: JSX.Element;
  open: boolean;
  onToggle: () => void;
  class?: JSX.ClassValue;
  /** For the specs, which fold this is. */
  name: string;
}) {
  return (
    <button
      type="button"
      class={["usage-row usage-fold", props.class]}
      data-fold={props.name}
      aria-expanded={props.open ? "true" : "false"}
      onClick={() => props.onToggle()}
    >
      <span class="usage-fold-label">{props.label}</span>
      <span class="chevron">
        <ChevronDown />
      </span>
    </button>
  );
}

/** The rest of a list: it opens in place and then is gone. */
export function More(props: {
  label: string;
  name: string;
  onOpen: () => void;
}) {
  return (
    <button
      type="button"
      class="usage-row usage-fold"
      data-fold={props.name}
      onClick={() => props.onOpen()}
    >
      <span class="usage-fold-label">{props.label}</span>
      <span class="chevron">
        <ChevronDown />
      </span>
    </button>
  );
}

/**
 * Where each name of a phone's list starts: long ones that begin alike give
 * their common start to «…», so closed rows still differ. The whole name is
 * in the title and in the opened row.
 */
export function createCuts(
  names: () => readonly string[],
): (name: string, room: number) => number {
  const starts = createMemo(() => sharedStarts(names()));
  return (name, room) => nameCut(name, starts().get(name) ?? 0, room);
}

/** A name from `cut` on; what is left out stays for a screen reader. */
export function CutName(props: { name: string; cut?: number }) {
  return (
    <Show when={props.cut} fallback={props.name}>
      {(cut) => (
        <>
          <span class="visually-hidden">{props.name.slice(0, cut())}</span>
          <span class="usage-cut">{props.name.slice(cut())}</span>
        </>
      )}
    </Show>
  );
}

/** A row's number without its unit, which the legend above the list names. */
export function Brief(props: { short: string; full: string }) {
  return (
    <span class="usage-brief" title={props.full}>
      <span aria-hidden="true">{props.short}</span>
      <span class="visually-hidden">{props.full}</span>
    </span>
  );
}

/** The equivalent in a phone's row, never cut; its detail has the full form. */
export function PriceBrief(props: {
  row: { equivalent: Equivalent; tokens: Tokens };
  inColumn?: boolean;
}) {
  return (
    <span class="usage-brief muted" data-price title={priceText(props.row)}>
      <span aria-hidden="true">{priceShort(props.row, props.inColumn)}</span>
      <span class="visually-hidden">{priceText(props.row)}</span>
    </span>
  );
}

/** What the numbers of a phone's rows are, in their order. */
export function Legend(props: { text: string }) {
  return (
    <p class="usage-legend muted" aria-hidden="true">
      {props.text}
    </p>
  );
}

export function WindowValue(props: {
  window: LimitWindow;
  muted?: boolean;
  detail?: boolean;
  summary?: boolean;
  /** Another line of the detail says when this window runs out. */
  paced?: boolean;
  /** What new agents have left in it. */
  room?: string | null;
}) {
  const view = () => windowView(props.window);
  const remaining = () => {
    const value = view().percent;
    return value === null ? null : quotaRemaining(value, props.window.reached);
  };
  const fill = () => remaining() ?? 0;
  const reached = () =>
    remaining() === 0 ||
    (props.window.state === "current" && props.window.reached);
  const forecast = () =>
    (props.summary || props.detail) && !props.paced
      ? props.window.forecast
      : undefined;
  const unreportedPercent = () =>
    forecast()?.verdict === "not_enough_data" &&
    props.window.used_percent === null &&
    props.window.state === "current" &&
    !props.window.reached;
  const note = () =>
    unreportedPercent()
      ? null
      : (view().note ?? (reached() ? text.limits.reached : null));
  const said = () => [note(), view().end].filter((part) => part !== null);
  return (
    <span class="usage-window" data-muted={props.muted ? "" : undefined}>
      <Show when={remaining() !== null}>
        <span class="usage-window-value">
          <Bar value={fill()} tone={quotaTone(fill())} />
          <Show when={remaining()}>
            {(value) => (
              <span class="usage-percent">{strings.quota.left(value())}</span>
            )}
          </Show>
        </span>
      </Show>
      <Show when={said().length > 0}>
        <span class="usage-window-text">
          <Show when={reached() && note()} fallback={text.list(said())}>
            {(word) => (
              <>
                <span class="usage-window-reached">{word()}</span>
                <Show when={view().end}>{(end) => text.list(["", end()])}</Show>
              </>
            )}
          </Show>
        </span>
      </Show>
      <Show when={props.room}>
        {(said) => (
          <span class="usage-window-room" data-room>
            {said()}
          </span>
        )}
      </Show>
      <Forecast
        forecast={forecast()}
        resetsAt={props.window.resets_at}
        unreportedPercent={unreportedPercent()}
        summary={props.summary}
      />
    </span>
  );
}

export function TokenKinds(props: { tokens: Tokens }) {
  const kinds = strings.usage.spend.kinds;
  const rows = () => [
    { label: kinds.input, value: props.tokens.input_tokens },
    { label: kinds.cache_write, value: props.tokens.cache_write_tokens },
    { label: kinds.cache_read, value: props.tokens.cache_read_tokens },
    { label: kinds.output, value: props.tokens.output_tokens },
  ];
  return (
    <dl class="usage-kinds">
      <For each={rows()}>
        {(row) => (
          <div>
            <dt>{row.label}</dt>
            <dd>{strings.usage.spend.amount(row.value)}</dd>
          </div>
        )}
      </For>
    </dl>
  );
}

/** The equivalent in full, then the site and date of each price behind it. */
export function Price(props: {
  row: { equivalent: Equivalent; tokens: Tokens; rate_ids: readonly string[] };
  rates: readonly Rate[];
  /** Why a price may be missing is said once, for the row these are part of. */
  part?: boolean;
}) {
  return (
    <div class="usage-price">
      <p data-price>{priceText(props.row)}</p>
      <Show when={!props.part && props.row.equivalent.state !== "priced"}>
        <p class="muted">{text.spend.unpricedDetail}</p>
      </Show>
      <For each={rateTexts(props.row.rate_ids, props.rates)}>
        {(rate) => <p class="muted">{rate}</p>}
      </For>
    </div>
  );
}

export function CoverageLines(props: { coverage: SpendResult["coverage"] }) {
  const said = () => coverageTexts(props.coverage);
  return (
    <div class="usage-coverage">
      <ul>
        <For each={said().lines}>{(line) => <li>{line}</li>}</For>
      </ul>
      <Show when={said().causes}>
        <p class="muted">{text.spend.causes}</p>
      </Show>
    </div>
  );
}

/**
 * Launches with no recorded usage: one line that opens on a phone, open under
 * the table on a wide window. Nothing when every launch left usage.
 */
export function Coverage(props: {
  coverage: SpendResult["coverage"];
  wide: boolean;
}) {
  const [open, setOpen] = createSignal(false);
  const missing = () => missingLaunches(props.coverage);
  return (
    <Show when={missing() > 0}>
      <Show
        when={!props.wide}
        fallback={
          <section class="usage-under">
            <h3>{text.spend.missing(missing())}</h3>
            <CoverageLines coverage={props.coverage} />
          </section>
        }
      >
        <div class="usage-item">
          <Fold
            name="coverage"
            label={text.spend.missing(missing())}
            open={open()}
            onToggle={() => setOpen((shown) => !shown)}
          />
          <Show when={open()}>
            <div class="usage-detail">
              <CoverageLines coverage={props.coverage} />
            </div>
          </Show>
        </div>
      </Show>
    </Show>
  );
}

/**
 * The longer list is another request: the button that asked for it stays
 * until the answer, then focus moves to the first row the answer added,
 * unless it went elsewhere meanwhile.
 */
export function createLanding(
  list: () => HTMLElement | undefined,
  count: () => number,
): () => void {
  let waiting = false;
  createEffect(count, (rows) => {
    if (!waiting || rows <= firstRows) return;
    waiting = false;
    const active = document.activeElement;
    if (!active || active === document.body) focusRow(list(), firstRows);
  });
  return () => {
    waiting = true;
  };
}

/** Opening «Ещё N» removes its button; focus goes to the first row it added. */
export function focusRow(list: HTMLElement | undefined, index: number) {
  list?.querySelectorAll<HTMLElement>("[data-usage-row]").item(index)?.focus();
}
