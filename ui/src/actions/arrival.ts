// ADE-281, reviews B30 to B36: a palette action that takes the owner to
// another tab of a project, or to a tab of another project. The palette
// marks the navigation before the action runs (`beginArrival`). While the
// mark holds and the address shows another project tab than the one the
// action started on, the destination's views focus and scroll through
// `focusQuietly` and `revealQuietly`, which never scroll: the page and its
// tab bar stay where they were. Once the action's waits and the core's
// replies are over, the focus ends inside the destination panel: on what
// the destination focused itself, else on the action's own target when it
// can take the focus, else on the panel's heading. An action that stays on
// its tab, and navigation that does not come from the palette, keep their
// own focus and scroll.
import { isRendered } from "../format";

/** Where the address puts the owner. */
interface Place {
  section: string;
  project: string;
  tab: string;
}

function placeNow(): Place {
  const params = new URLSearchParams(location.search);
  return {
    section: params.get("section") ?? "",
    project: params.get("project") ?? "",
    tab: params.get("tab") ?? "",
  };
}

const samePlace = (a: Place, b: Place) =>
  a.section === b.section && a.project === b.project && a.tab === b.tab;

/** A project's page is what `place` shows. */
const onProject = (place: Place) =>
  (place.section === "" || place.section === "projects") &&
  place.project !== "";

interface Arrival {
  from: Place;
  frames: number;
  /** Until when the action's own `pending` checks are waited for. */
  until: number;
  pending: (() => boolean)[];
  target?: () => HTMLElement | null | undefined;
  /** The heading the arrival focused while the destination had nothing. */
  placed?: HTMLElement;
  /** Dialogs open before the action ran; one it opens is part of it. */
  dialogs: ReadonlySet<Element>;
  frame: number;
}

let current: Arrival | undefined;
/** The palette's waits for a host to come on screen (hosts.ts). */
let waits = 0;

/** Frames the destination has to focus something of its own. */
const settleFrames = 4;
/** The longest wait for a core reply the action named. */
const pendingMs = 15000;

const controls =
  'a[href], button, input, select, textarea, [tabindex]:not([tabindex="-1"])';

/** The element can take the focus and does something with it. */
function usable(element: HTMLElement): boolean {
  return (
    isRendered(element) &&
    !element.matches(':disabled, [aria-disabled="true"]') &&
    (element.tabIndex >= 0 || element.hasAttribute("tabindex"))
  );
}

/** The panel of the project tab on screen. */
function shownPanel(): HTMLElement | null {
  const page = [
    ...document.querySelectorAll<HTMLElement>(".project-page"),
  ].find(isRendered);
  const panel = page?.querySelector<HTMLElement>(
    ".project-panel:not([hidden])",
  );
  return panel && isRendered(panel) ? panel : null;
}

/** The panel's heading, focusable by script; else the panel or a control. */
function headingOf(panel: HTMLElement): HTMLElement | null {
  const heading = [
    ...panel.querySelectorAll<HTMLElement>("[data-view-title], h2, h3, h4"),
  ].find(isRendered);
  if (heading) {
    if (!heading.hasAttribute("tabindex")) heading.tabIndex = -1;
    return heading;
  }
  if (panel.hasAttribute("tabindex")) return panel;
  return (
    [...panel.querySelectorAll<HTMLElement>(controls)].find(usable) ?? null
  );
}

/** Puts the focus inside the destination panel without a scroll. */
function settle(arrival: Arrival) {
  const panel = shownPanel();
  if (!panel) return;
  const active = document.activeElement;
  if (
    active instanceof HTMLElement &&
    active !== arrival.placed &&
    panel.contains(active) &&
    usable(active)
  )
    return;
  const target = arrival.target?.();
  if (target && panel.contains(target) && usable(target)) {
    target.focus({ preventScroll: true });
    if (document.activeElement === target) {
      arrival.placed = undefined;
      return;
    }
  }
  if (arrival.placed && active === arrival.placed && panel.contains(active))
    return;
  const heading = headingOf(panel);
  if (!heading) return;
  heading.focus({ preventScroll: true });
  arrival.placed = heading;
}

function dialogOpened(arrival: Arrival): boolean {
  return [...document.querySelectorAll("dialog[open]")].some(
    (dialog) => !arrival.dialogs.has(dialog),
  );
}

function tick() {
  const arrival = current;
  if (!arrival) return;
  arrival.frames += 1;
  const here = placeNow();
  // A dialog the action opened (a confirmation) keeps its own focus.
  if (
    !samePlace(here, arrival.from) &&
    onProject(here) &&
    !dialogOpened(arrival)
  )
    settle(arrival);
  const waiting =
    arrival.frames < settleFrames ||
    waits > 0 ||
    dialogOpened(arrival) ||
    (performance.now() < arrival.until &&
      arrival.pending.some((each) => each()));
  if (waiting) arrival.frame = requestAnimationFrame(tick);
  else endArrival();
}

/**
 * The owner acts again: the arrival ends where it is. A dialog the action
 * opened (a confirmation) is part of the action.
 */
function interrupt(event: Event) {
  const arrival = current;
  const dialog =
    event.target instanceof Element ? event.target.closest("dialog") : null;
  if (arrival && dialog?.open && !arrival.dialogs.has(dialog)) return;
  endArrival();
}

function endArrival() {
  const arrival = current;
  if (!arrival) return;
  current = undefined;
  cancelAnimationFrame(arrival.frame);
  window.removeEventListener("pointerdown", interrupt, true);
  window.removeEventListener("keydown", interrupt, true);
}

/** The palette runs an action: what it opens is an arrival. */
export function beginArrival(): void {
  endArrival();
  const arrival: Arrival = {
    from: placeNow(),
    frames: 0,
    until: performance.now() + pendingMs,
    pending: [],
    dialogs: new Set(document.querySelectorAll("dialog[open]")),
    frame: 0,
  };
  current = arrival;
  window.addEventListener("pointerdown", interrupt, true);
  window.addEventListener("keydown", interrupt, true);
  arrival.frame = requestAnimationFrame(tick);
}

/**
 * What the running action waits for (a core reply) and the control it means
 * to leave the focus on; outside an arrival, nothing.
 */
export function expectArrival(expected: {
  target?: () => HTMLElement | null | undefined;
  pending?: () => boolean;
}): void {
  if (!current) return;
  if (expected.target) current.target = expected.target;
  if (expected.pending) current.pending.push(expected.pending);
}

/**
 * The action opened a project as it was left, which is an ordinary
 * opening: only a tab it chooses there afterwards is the arrival's move.
 */
export function rebaseArrival(): void {
  if (!current) return;
  current.from = placeNow();
  current.placed = undefined;
}

/** A palette action has taken the owner to another project tab. */
export function arriving(): boolean {
  if (!current) return false;
  const here = placeNow();
  return !samePlace(here, current.from) && onProject(here);
}

/** A wait of the palette's for a host; the arrival lasts until it ends. */
export function trackWait(): () => void {
  waits += 1;
  let open = true;
  return () => {
    if (!open) return;
    open = false;
    waits -= 1;
  };
}

/**
 * Focuses `element` as the view asks; on an arrival, or when `quiet` says
 * so for a wait that began on one, without a scroll.
 */
export function focusQuietly(
  element: HTMLElement | null | undefined,
  options?: FocusOptions,
  quiet = arriving(),
): void {
  if (!element) return;
  element.focus(quiet ? { ...options, preventScroll: true } : options);
}

/** Scrolls `element` into view as the view asks; on an arrival, not at all. */
export function revealQuietly(
  element: Element | null | undefined,
  options?: ScrollIntoViewOptions,
  quiet = arriving(),
): void {
  if (element && !quiet) element.scrollIntoView(options);
}
