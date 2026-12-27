// ADE-73: «⋯», a button and the actions under it. The panel opens under the
// button and closes on a choice, Escape (focus back on the button), a press
// outside it, or when focus leaves it.
import { createEffect, createSignal, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { InfoIcon, MoreIcon } from "./icons";
import "./menus.css";

/**
 * Places an open panel under its button, inside the window: fixed, so no
 * column's edge or scroll cuts it, and moved along when a column scrolls.
 * Where it fits neither below nor above, it takes the larger side, capped to
 * it, and scrolls inside (ADE-73 review B4). An expanded editor can use the
 * viewport when neither side fits it.
 */
export function placeUnder(
  open: () => boolean,
  toggle: () => HTMLElement | undefined,
  panel: () => HTMLElement | undefined,
  {
    fixedWhileOpen = false,
    expanded,
    fromStart = false,
    cutRow,
    viewportTop,
  }: {
    fixedWhileOpen?: boolean;
    expanded?: () => boolean;
    /** The left edges are in line, not the right ones. */
    fromStart?: boolean;
    /** If the panel scrolls, let its lower edge show part of an action. */
    cutRow?: string;
    /** Keep the menu below navigation that must stay clickable. */
    viewportTop?: () => number;
  } = {},
) {
  createEffect(
    () => (open() ? { expanded: expanded?.() } : undefined),
    (state) => {
      if (!state) return;
      const showMore = () => {
        const box = panel();
        if (box && state.expanded && viewportTop) {
          box.toggleAttribute("data-more-above", box.scrollTop > 1);
          box.toggleAttribute(
            "data-more-below",
            box.scrollHeight - box.clientHeight - box.scrollTop > 1,
          );
        }
      };
      const place = () => {
        const button = toggle();
        const box = panel();
        if (!button || !box) return;
        const margin = 8;
        const topLimit = Math.max(margin, viewportTop?.() ?? margin);
        const at = button.getBoundingClientRect();
        // Its whole height, read without lifting the cap: lifting it would
        // reset the panel's own scroll (review 2, N1).
        const width = box.offsetWidth;
        // A panel can scroll its fields between a fixed title and actions.
        const inner = box.querySelector<HTMLElement>("[data-place-scroll]");
        const innerOverflow = inner
          ? inner.scrollHeight - inner.clientHeight
          : 0;
        const height =
          box.scrollHeight +
          box.offsetHeight -
          box.clientHeight +
          innerOverflow;
        const left = Math.min(
          Math.max(margin, fromStart ? at.left : at.right - width),
          window.innerWidth - margin - width,
        );
        const below = Math.max(topLimit, at.bottom + 4);
        const above = Math.min(window.innerHeight - margin, at.top - 4);
        const roomBelow = window.innerHeight - margin - below;
        const roomAbove = above - topLimit;
        const whole = Math.max(0, window.innerHeight - margin - topLimit);
        // A form that fits above can grow into its inner scroll region.
        const [edge, cap, alignBottom]: [number, number, boolean?] =
          height <= roomBelow
            ? [below, roomBelow]
            : height <= roomAbove
              ? [above, inner ? height : roomAbove, true]
              : state.expanded || Math.max(roomBelow, roomAbove) < 120
                ? [topLimit, whole]
                : roomBelow >= roomAbove
                  ? [below, roomBelow]
                  : [above, roomAbove, true];
        let limit = Math.min(cap, whole);
        if (cutRow && !state.expanded && height > limit) {
          const boxTop = box.getBoundingClientRect().top;
          const borderBottom =
            box.offsetHeight - box.clientHeight - box.clientTop;
          let middle = 0;
          for (const row of box.querySelectorAll(cutRow)) {
            const rect = row.getBoundingClientRect();
            const midpoint =
              rect.top -
              boxTop +
              box.scrollTop +
              rect.height / 2 +
              borderBottom;
            if (midpoint > middle && midpoint <= limit) middle = midpoint;
          }
          if (middle > 0) limit = middle;
        }
        const top = alignBottom ? edge - Math.min(height, limit) : edge;
        box.style.left = `${Math.max(margin, left)}px`;
        box.style.top = `${top}px`;
        box.style.maxBlockSize = `${limit}px`;
        showMore();
      };
      place();
      const box = panel();
      if (box && state.expanded && viewportTop) {
        // The same list remains mounted while closed. Start a new visit at
        // its first row instead of restoring the previous scroll position.
        box.scrollTop = 0;
        showMore();
      }
      window.addEventListener("resize", place);
      // A role menu stays fixed during live header updates. Opening or closing
      // its editor explicitly refits it after the menu content changes.
      if (fixedWhileOpen) {
        const frame = expanded ? requestAnimationFrame(place) : undefined;
        return () => {
          if (frame !== undefined) cancelAnimationFrame(frame);
          window.removeEventListener("resize", place);
        };
      }

      // A column's scroll moves the button; the panel's own scroll does not.
      const scrolled = (event: Event) => {
        const box = panel();
        if (box && event.target instanceof Node && box.contains(event.target))
          return;
        place();
      };
      const frame = requestAnimationFrame(place);
      const observer =
        box && state.expanded ? new ResizeObserver(place) : undefined;
      if (observer && box) {
        observer.observe(box);
        if (viewportTop) {
          // A wrapped or replaced hint can change overflow at the same cap.
          for (const row of box.children) observer.observe(row);
          box.addEventListener("scroll", showMore);
        }
      }
      window.addEventListener("scroll", scrolled, true);
      return () => {
        observer?.disconnect();
        box?.removeEventListener("scroll", showMore);
        cancelAnimationFrame(frame);
        window.removeEventListener("scroll", scrolled, true);
        window.removeEventListener("resize", place);
      };
    },
  );
}

/** A panel's scroll as last seen, and how much of it is there for the line. */
export interface PanelScroll {
  at: number;
  forLine: number;
}

/**
 * Takes a line that came (`by` over zero) or went above a placed panel's rows
 * at the panel's top edge, so the rows keep their place on the screen and the
 * panel its bottom edge. What the window has no room for is scrolled past, and
 * back when the line goes. The scroll comes from the caller: the browser may
 * have cut the panel's own as the line went.
 */
export function growAbove(panel: HTMLElement, by: number, scroll: PanelScroll) {
  const { top } = panel.getBoundingClientRect();
  const cap = parseFloat(panel.style.maxBlockSize);
  // The cap can be larger than the panel: its height without the change counts.
  panel.style.maxBlockSize = "none";
  const height = Math.min(cap, panel.getBoundingClientRect().height - by);
  // Whole pixels, as browsers round a scroll; the edge takes the rest.
  const past =
    by > 0
      ? Math.ceil(Math.max(0, by - (top - 8)))
      : -Math.floor(Math.min(-by, scroll.forLine, scroll.at));
  const up = by - past;
  panel.style.top = `${top - up}px`;
  panel.style.maxBlockSize = `${height + up}px`;
  scroll.at += past;
  scroll.forLine += past;
  panel.scrollTop = scroll.at;
}

/** Closes `open` on a press outside `root` while it is open. */
function closeOutside(
  open: () => boolean,
  close: () => void,
  root: () => HTMLElement | undefined,
) {
  createEffect(open, (shown) => {
    if (!shown) return;
    const outside = (event: PointerEvent) => {
      const element = root();
      if (
        element &&
        event.target instanceof Node &&
        element.contains(event.target)
      )
        return;
      close();
    };
    document.addEventListener("pointerdown", outside);
    return () => document.removeEventListener("pointerdown", outside);
  });
}

export function MoreMenu(props: {
  /** The button's name: what the actions are for. */
  label: string;
  class?: string;
  /**
   * The button's visible content in place of «⋯», which then names it; the
   * panel keeps `label`.
   */
  toggle?: JSX.Element;
  /** The icon in place of «⋯»; `label` still names the button. */
  icon?: JSX.Element;
  toggleRef?: (button: HTMLButtonElement) => void;
  /** Use the viewport below this pixel when neither side of the button fits. */
  fitViewport?: () => number;
  children: JSX.Element;
}) {
  const id = createUniqueId();
  const [open, setOpen] = createSignal(false);
  let root: HTMLDivElement | undefined;
  let toggle: HTMLButtonElement | undefined;
  let list: HTMLDivElement | undefined;
  closeOutside(
    open,
    () => setOpen(false),
    () => root,
  );
  placeUnder(
    open,
    () => toggle,
    () => list,
    {
      expanded: () => Boolean(props.fitViewport),
      viewportTop: () => props.fitViewport?.() ?? 0,
    },
  );
  return (
    <div
      class={props.class ? `more-menu ${props.class}` : "more-menu"}
      ref={(element) => (root = element)}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || !open()) return;
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        toggle?.focus();
      }}
      onFocusOut={(event) => {
        const next = event.relatedTarget;
        if (open() && next instanceof Node && root && !root.contains(next))
          setOpen(false);
      }}
    >
      <button
        type="button"
        class={
          props.toggle
            ? "quiet more-menu-toggle more-menu-text"
            : "icon-button more-menu-toggle"
        }
        aria-label={props.toggle ? undefined : props.label}
        title={props.label}
        aria-expanded={open() ? "true" : "false"}
        aria-controls={id}
        ref={(element) => {
          toggle = element;
          props.toggleRef?.(element);
        }}
        onClick={(event) => {
          if (!open() && props.fitViewport)
            event.currentTarget.focus({ preventScroll: true });
          setOpen((shown) => !shown);
        }}
      >
        {props.toggle ?? props.icon ?? <MoreIcon />}
      </button>
      <div
        id={id}
        class="more-menu-list"
        ref={(element) => (list = element)}
        role="group"
        aria-label={props.label}
        hidden={!open()}
        onClick={(event) => {
          // A choice closes it; a field inside it (a dropdown) does not.
          if (
            event.target instanceof Element &&
            event.target.closest(".more-menu-list > button")
          )
            setOpen(false);
        }}
      >
        {props.children}
      </div>
    </div>
  );
}

/**
 * ⓘ: explanations kept off the screen until asked for. The button's tooltip
 * and description carry the text too, so it is read without opening.
 */
export function InfoTip(props: {
  label: string;
  /** The text as one line, for the tooltip and the description. */
  summary: string;
  children: JSX.Element;
}) {
  const id = createUniqueId();
  const described = createUniqueId();
  const [open, setOpen] = createSignal(false);
  let root: HTMLSpanElement | undefined;
  let toggle: HTMLButtonElement | undefined;
  let panel: HTMLDivElement | undefined;
  closeOutside(
    open,
    () => setOpen(false),
    () => root,
  );
  placeUnder(
    open,
    () => toggle,
    () => panel,
  );
  return (
    <span
      class="info-tip"
      ref={(element) => (root = element)}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || !open()) return;
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        toggle?.focus();
      }}
      onFocusOut={(event) => {
        // Review N1: focus moving on to the page closes it, as «⋯» does.
        const next = event.relatedTarget;
        if (open() && next instanceof Node && root && !root.contains(next))
          setOpen(false);
      }}
    >
      <button
        type="button"
        class="icon-button info-tip-toggle"
        aria-label={props.label}
        title={props.summary}
        aria-describedby={described}
        aria-expanded={open() ? "true" : "false"}
        aria-controls={id}
        ref={(element) => (toggle = element)}
        onClick={() => setOpen((shown) => !shown)}
      >
        <InfoIcon />
      </button>
      <span id={described} hidden>
        {props.summary}
      </span>
      <div
        id={id}
        class="info-tip-panel"
        ref={(element) => (panel = element)}
        hidden={!open()}
      >
        {props.children}
      </div>
    </span>
  );
}
