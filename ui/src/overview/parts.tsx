// Pieces every overview block shares: the card with its heading, the row that
// opens in place, a usage bar, the «нет данных» state, and a link that opens
// a tab in place.
import { Show, createSignal, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { useAway } from "../core/parts";
import { ChevronDown } from "../shell/icons";
import { opensInPlace } from "../shell/Sections";
import { strings } from "../strings";

export function ShowAll(props: {
  count: number;
  controls: string;
  expanded: boolean;
  onToggle: () => void;
}) {
  const labels = strings.team.tasks;
  return (
    <button
      type="button"
      class="ov-button ov-show-all quiet"
      aria-controls={props.controls}
      aria-expanded={props.expanded ? "true" : "false"}
      onClick={props.onToggle}
    >
      {props.expanded ? labels.showFewer : labels.showAll(props.count)}
    </button>
  );
}

/** A list that reveals the remaining rows in place. */
export function ListPreview(props: {
  count: number;
  initial: number;
  children: (limit: () => number, id: string) => JSX.Element;
}) {
  const id = createUniqueId();
  const [all, setAll] = createSignal(false);
  const limit = () => (all() ? props.count : props.initial);
  return (
    <>
      {props.children(limit, id)}
      <Show when={props.count > props.initial}>
        <ShowAll
          count={props.count}
          controls={id}
          expanded={all()}
          onToggle={() => setAll((value) => !value)}
        />
      </Show>
    </>
  );
}

/** A block of the overview: icon, title with qualifier, an optional head control. */
export function Card(props: {
  area: string;
  icon?: JSX.Element;
  title: string;
  qualifier?: string;
  /** A count chip after the title. */
  count?: number;
  shortPreview?: boolean;
  foldedWorkingPreview?: boolean;
  spendRoom?: "narrow" | "wide";
  head?: JSX.Element;
  children: JSX.Element;
}) {
  const titleId = createUniqueId();
  return (
    <section
      class={`ov-card ov-${props.area}`}
      aria-labelledby={titleId}
      data-short-preview={props.shortPreview ? "" : undefined}
      data-folded-working-preview={props.foldedWorkingPreview ? "" : undefined}
      data-spend-room={props.spendRoom}
    >
      <div class="ov-head">
        {props.icon}
        <h3 id={titleId}>
          {props.title}
          <Show when={props.qualifier}>
            {(qualifier) => (
              <>
                {" "}
                <span class="qualifier">{qualifier()}</span>
              </>
            )}
          </Show>
        </h3>
        <Show when={props.count !== undefined && props.count > 0}>
          <span class="count">{strings.number(props.count ?? 0)}</span>
        </Show>
        <Show when={props.head}>
          <div class="ov-head-end">{props.head}</div>
        </Show>
      </div>
      {props.children}
    </section>
  );
}

/** What a row's summary says when there is nothing to show. */
export const noValue = "—";

/**
 * A block drawn as one row that opens in place (ADE-73, the v3 references'
 * «Нагрузка», «Деплой», «Worktree», «Модели», «Расход»): icon, title, a
 * one-line summary, the row's own links, and a chevron. Its button lies under
 * the whole row. The details below stay in the page while closed, only
 * hidden, so what reads them finds them.
 */
export function RowBlock(props: {
  area: string;
  icon: JSX.Element;
  title: string;
  qualifier?: string;
  /** One line; `noValue` when there is nothing to show. */
  summary: string;
  /** Raw identifier for the summary, shown on hover and read with it. */
  summaryDescription?: string;
  /** Shown where the row is too narrow for the summary, which is read out. */
  brief?: string;
  /** The summary is a name, such as a server's: not translated, in mono. */
  literal?: boolean;
  /** Links and buttons of the row itself, before the chevron. */
  end?: JSX.Element;
  expanded: boolean;
  onToggle: () => void;
  /** The details. */
  children: JSX.Element;
  /** Kept outside the hidden details, such as a dialog the row opens. */
  outside?: JSX.Element;
}) {
  const titleId = createUniqueId();
  const summaryId = createUniqueId();
  const descriptionId = createUniqueId();
  const panelId = createUniqueId();
  return (
    <section
      class={`ov-card ov-${props.area} ov-disclosure ov-row-block`}
      aria-labelledby={titleId}
      data-expanded={props.expanded ? "" : undefined}
    >
      <button
        type="button"
        class="ov-disclosure-hit"
        aria-expanded={props.expanded ? "true" : "false"}
        aria-controls={panelId}
        aria-labelledby={titleId}
        aria-describedby={
          props.summaryDescription ? `${summaryId} ${descriptionId}` : summaryId
        }
        title={props.summaryDescription}
        onClick={() => props.onToggle()}
      />
      <div class="ov-row-head">
        {props.icon}
        <h3 id={titleId} class="ov-row-title">
          {props.title}
          <Show when={props.qualifier}>
            {(qualifier) => (
              <>
                {" "}
                <span class="qualifier">{qualifier()}</span>
              </>
            )}
          </Show>
        </h3>
        <span
          id={summaryId}
          class={[
            "ov-row-summary",
            `ov-${props.area}-summary`,
            { literal: props.literal },
          ]}
          translate={props.literal ? "no" : undefined}
          title={props.summaryDescription ?? props.summary}
        >
          <Show when={props.brief} fallback={props.summary}>
            {(brief) => (
              <>
                <span class="visually-hidden">{props.summary}</span>
                <span class="ov-row-full" aria-hidden="true">
                  {props.summary}
                </span>
                <span class="ov-row-brief" aria-hidden="true">
                  {brief()}
                </span>
              </>
            )}
          </Show>
        </span>
        <Show when={props.summaryDescription}>
          {(description) => (
            <span id={descriptionId} hidden>
              {description()}
            </span>
          )}
        </Show>
        <Show when={props.end}>
          <span class="ov-row-end">{props.end}</span>
        </Show>
        <span class="chevron">
          <ChevronDown />
        </span>
      </div>
      <div id={panelId} class="ov-row-panel" hidden={!props.expanded}>
        {props.children}
      </div>
      {props.outside}
    </section>
  );
}

/** «нет данных» and one line on where the data will come from. */
export function NoData(props: { title?: string; text: string }) {
  return (
    <p class="ov-empty">
      <span class="ov-empty-title">
        {props.title ?? strings.overview.noData}
      </span>{" "}
      <span class="muted">{props.text}</span>
    </p>
  );
}

/** Nothing in a card; without a connection nobody knows that, and it says so. */
export function Empty(props: { title: string; text: string }) {
  const away = useAway();
  return (
    <Show
      when={away()}
      fallback={<NoData title={props.title} text={props.text} />}
    >
      <NoData text={strings.usage.problems.offline} />
    </Show>
  );
}

/** A usage bar, decorative: the number beside it carries the value. */
export function Bar(props: { value: number; tone?: "warn" | "danger" }) {
  const width = () => {
    const value = Math.min(100, props.value);
    return value > 0 ? `max(4px, ${value}%)` : "0%";
  };
  return (
    <span
      class="ov-bar"
      data-tone={props.tone}
      data-empty={props.value === 0 ? "" : undefined}
      aria-hidden="true"
    >
      <span class="ov-bar-fill" style={{ "inline-size": width() }} />
    </span>
  );
}

/** Capacity warns from 80 % occupied and is critical from 95 %. */
export function usageTone(value: number): "warn" | "danger" | undefined {
  if (value >= 95) return "danger";
  return value >= 80 ? "warn" : undefined;
}

/** A link that opens a tab or section in place, and in a new tab on Ctrl+click. */
export function PlaceLink(props: {
  href: string;
  onOpen: () => void;
  class?: string;
  label?: string;
  children: JSX.Element;
}) {
  return (
    <a
      class={props.class}
      href={props.href}
      aria-label={props.label}
      onClick={(event) => {
        if (!opensInPlace(event)) return;
        event.preventDefault();
        props.onOpen();
      }}
    >
      {props.children}
    </a>
  );
}
