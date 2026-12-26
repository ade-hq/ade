// Where a section's page stood when a press on it led elsewhere. The place is
// kept in that page's own history entry, so Back finds the list as it was
// left. A row is found by its name and put back where it was in the window:
// rows above it may have come or gone meanwhile.
import { isRendered } from "../format";

const placeMark = "adeListPlace";

interface Place {
  /** How far the page was scrolled. */
  top: number;
  /** The row the press was in, and its distance from the window's top. */
  row?: { selector: string; offset: number };
}

/** What names a row and the group around it. */
const names = [
  "data-kind",
  "data-project",
  "data-waiting",
  "data-role",
  "data-line",
];
const rowNames = names.slice(1).map((name) => `[${name}]`);

/** A section's page scrolls in the shell, and on a phone in the document. */
function pageScroller(): Element | null {
  const shell = document.getElementById("main");
  return shell && getComputedStyle(shell).overflowY === "auto"
    ? shell
    : document.scrollingElement;
}

/**
 * Wide layouts scroll the tab body, tablets scroll the pane, and phones
 * scroll the document.
 */
export function projectScroller() {
  const body = document.querySelector<HTMLElement>(".pane .project-body");
  if (body && getComputedStyle(body).overflowY === "auto") return body;
  const pane = body?.closest(".pane");
  return pane && getComputedStyle(pane).overflowY === "auto"
    ? pane
    : document.scrollingElement;
}

/** The names of the element and of what it is in, outermost first. */
function selectorOf(row: Element): string {
  const parts: string[] = [];
  for (let at: Element | null = row; at; at = at.parentElement) {
    const element = at;
    const own = names
      .filter((name) => element.hasAttribute(name))
      .map(
        (name) => `[${name}="${CSS.escape(element.getAttribute(name) ?? "")}"]`,
      );
    if (own.length > 0) parts.unshift(own.join(""));
  }
  return parts.join(" ");
}

function placeIn(state: unknown): Place | undefined {
  return typeof state === "object" && state !== null
    ? (state as { [placeMark]?: Place })[placeMark]
    : undefined;
}

function write(place: Place | undefined) {
  const state: unknown = history.state;
  history.replaceState(
    { ...(typeof state === "object" ? state : null), [placeMark]: place },
    "",
  );
}

/** Before a press in a row of «Обзор» or «Агенты» leads elsewhere. */
export function keepRow(pressed: Element): void {
  const row = pressed.closest(".waiting-page, .project-summary, .global-roster")
    ? pressed.closest(rowNames.join())
    : null;
  if (!row) return;
  write({
    top: pageScroller()?.scrollTop ?? 0,
    row: {
      selector: selectorOf(row),
      offset: row.getBoundingClientRect().top,
    },
  });
}

/** Before search or a notice leads elsewhere; a row kept just now stays. */
export function keepPlace(): void {
  if (!document.querySelector(".section-page") || placeIn(history.state))
    return;
  write({ top: pageScroller()?.scrollTop ?? 0 });
}

/** Input that only steps through the history, and leaves the list as it is. */
function travels(event: Event): boolean {
  if (event instanceof KeyboardEvent)
    return (
      [
        "Alt",
        "Control",
        "Meta",
        "Shift",
        "BrowserBack",
        "BrowserForward",
      ].includes(event.key) ||
      ((event.altKey || event.metaKey) &&
        ["ArrowLeft", "ArrowRight"].includes(event.key)) ||
      (event.metaKey && ["[", "]"].includes(event.key))
    );
  // Two fingers sideways on a touchpad.
  if (event instanceof WheelEvent)
    return Math.abs(event.deltaX) > Math.abs(event.deltaY);
  // The mouse's own Back and Forward buttons.
  return event instanceof PointerEvent && event.button > 2;
}

let release: (() => void) | undefined;

/**
 * Puts a section's page back where its history entry says it was left, with
 * the focus on the row; false where the entry says nothing. A list that is
 * still being read grows under the place, so it is held until the owner
 * scrolls or presses, or the focus goes elsewhere. The entry keeps the place
 * for Forward and Back again until the owner scrolls or presses in the list:
 * the next departure then has a place of its own.
 */
export function returnToPlace(): boolean {
  release?.();
  const place = placeIn(history.state);
  if (!place) return false;
  let placed: HTMLElement | null = document.getElementById("section-title");
  placed?.focus({ preventScroll: true });
  let found = false;
  let frame = 0;
  const letGo = () => {
    cancelAnimationFrame(frame);
    watching.disconnect();
  };
  /** Whether the list is still held. */
  const hold = (): boolean => {
    const active = document.activeElement;
    const scroller = pageScroller();
    const row = place.row
      ? document.querySelector<HTMLElement>(place.row.selector)
      : null;
    if (
      !scroller ||
      (active !== placed && active !== document.body) ||
      (found && !row)
    ) {
      letGo();
      return false;
    }
    if (!place.row || !row || !isRendered(row)) {
      scroller.scrollTop = place.top;
      return true;
    }
    if (!found) {
      found = true;
      const control = row.matches("a[href], button")
        ? row
        : (row.querySelector<HTMLElement>("a[href]") ??
          row.querySelector<HTMLElement>("button"));
      control?.focus({ preventScroll: true });
      if (control && document.activeElement === control) placed = control;
    }
    const moved = row.getBoundingClientRect().top - place.row.offset;
    if (Math.abs(moved) >= 1) scroller.scrollTop += moved;
    return true;
  };
  const watching = new MutationObserver(hold);
  const own = [
    "pointerdown",
    "touchstart",
    "touchmove",
    "wheel",
    "keydown",
    "click",
  ] as const;
  let touchedAt: number | undefined;
  const onInput = (event: Event) => {
    if (travels(event)) return;
    letGo();
    // A finger can also swipe Back: it counts once it scrolls or presses.
    const top = pageScroller()?.scrollTop;
    if (event.type === "touchstart") touchedAt = top;
    if (
      event.type === "pointerdown"
        ? event instanceof PointerEvent && event.pointerType === "touch"
        : event.type.startsWith("touch") && top === touchedAt
    )
      return;
    release?.();
    if (placeIn(history.state)) write(undefined);
  };
  release = () => {
    release = undefined;
    letGo();
    for (const name of own) window.removeEventListener(name, onInput, true);
  };
  for (const name of own)
    window.addEventListener(name, onInput, { capture: true, passive: true });
  watching.observe(document.body, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: ["hidden"],
  });
  // The browser can restore the document's own scroll after popstate.
  frame = requestAnimationFrame(() => {
    if (hold()) frame = requestAnimationFrame(hold);
  });
  hold();
  return true;
}
