// Pieces every overview block shares: the card with its heading, a usage bar,
// the «нет данных» state, and a link that opens a tab in place.
import { Show, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { opensInPlace } from "../shell/Sections";
import { strings } from "../strings";

/** A block of the overview: icon, title with qualifier, an optional head control. */
export function Card(props: {
  area: string;
  icon?: JSX.Element;
  title: string;
  qualifier?: string;
  /** A count chip after the title. */
  count?: number;
  head?: JSX.Element;
  children: JSX.Element;
}) {
  const titleId = createUniqueId();
  return (
    <section class={`ov-card ov-${props.area}`} aria-labelledby={titleId}>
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

/** A usage bar, decorative: the number beside it carries the value. */
export function Bar(props: { value: number; tone?: "warn" | "danger" }) {
  const width = () => `${String(Math.max(0, Math.min(100, props.value)))}%`;
  return (
    <span class="ov-bar" data-tone={props.tone} aria-hidden="true">
      <span class="ov-bar-fill" style={{ "inline-size": width() }} />
    </span>
  );
}

/** Amber from 80 %, red when spent. */
export function usageTone(value: number): "warn" | "danger" | undefined {
  if (value >= 100) return "danger";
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
