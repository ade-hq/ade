// ADE-281, reviews B30 to B42: a palette action that takes the owner to
// another tab of a project, or to a tab of another project. The palette
// gives each action a ticket before it runs (`beginArrival`). The ticket
// belongs to the action and to what it started:
// - A core request started for it (`createAction`) holds the ticket until
//   its reply, however long that takes. So do the palette's waits for a
//   host to come on screen and for a control to appear.
// - The steps that follow a reply or a wait run through `act`. A newer
//   palette action supersedes the ticket, and so does any move of the
//   owner's own after the action's last step: the address or the chosen
//   terminal changes after a key or a pointer of theirs (`noteMove`). That
//   holds for good, even when the owner comes back to where the action
//   left them; the ticket's later steps neither navigate nor focus, and
//   what the action started in the core goes on (review B42).
// - While no key or pointer of the owner's has come since the action's last
//   step, and the address shows another project tab than the one the
//   action started on, the destination's views focus and scroll through
//   `focusQuietly` and `revealQuietly`, which never scroll: the page and its
//   tab bar stay where they were. The focus then ends inside the
//   destination panel: on what the destination focused itself, else on the
//   action's own target when it can take the focus, else on the panel's
//   heading.
// An action that stays on its tab, a plain opening of a project, and
// navigation that does not come from the palette keep their own focus and
// scroll.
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
  /** Where the action started. */
  from: Place;
  /** Where the action's last step left the owner. */
  own: Place;
  /** No key or pointer of the owner's since the action's last step. */
  armed: boolean;
  /** The owner's keys and pointers since the action began. */
  inputs: number;
  /** A newer palette action or the owner's own move took over. */
  superseded: boolean;
  ended: boolean;
  /** Frames since the action's last step. */
  frames: number;
  /** The action's requests and waits still out. */
  holds: number;
  /** A view's own late read the focus waits for (a found message). */
  pending: { check: () => boolean; until: number }[];
  target?: () => HTMLElement | null | undefined;
  /** The heading the arrival focused while the destination had nothing. */
  placed?: HTMLElement;
  /** Dialogs open before the action ran; one it opens is part of it. */
  dialogs: ReadonlySet<Element>;
  frame: number;
}

let current: Arrival | undefined;

/** Frames the destination has to focus something of its own. */
const settleFrames = 4;
/** The longest wait for a view's own late read (`expectArrival`). */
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

/** The owner went elsewhere after the action's last step. */
const movedOn = (arrival: Arrival) =>
  !arrival.armed && !samePlace(placeNow(), arrival.own);

function schedule(arrival: Arrival) {
  if (!arrival.ended && arrival.frame === 0)
    arrival.frame = requestAnimationFrame(() => tick(arrival));
}

function tick(arrival: Arrival) {
  arrival.frame = 0;
  if (arrival.ended) return;
  if (movedOn(arrival)) {
    endArrival(arrival, true);
    return;
  }
  const here = placeNow();
  // What the action's step opens in its turn is the action's own.
  if (arrival.armed && !samePlace(here, arrival.own)) {
    arrival.own = here;
    arrival.frames = 0;
  }
  // A dialog the action opened (a confirmation) keeps its own focus.
  const dialog = dialogOpened(arrival);
  if (
    arrival.armed &&
    !dialog &&
    !samePlace(here, arrival.from) &&
    onProject(here)
  )
    settle(arrival);
  arrival.frames += 1;
  const now = performance.now();
  arrival.pending = arrival.pending.filter(
    (each) => now < each.until && each.check(),
  );
  if (arrival.frames < settleFrames || dialog || arrival.pending.length > 0)
    schedule(arrival);
  // Requests still out keep the ticket; their steps wake it.
  else if (arrival.holds === 0) endArrival(arrival, false);
}

/**
 * A key or a pointer of the owner's: the action's focus and its quiet
 * scroll stop until its next step. A dialog the action opened (a
 * confirmation) is part of the action.
 */
function onInput(event: Event) {
  const arrival = current;
  if (!arrival) return;
  const dialog =
    event.target instanceof Element ? event.target.closest("dialog") : null;
  if (dialog?.open && !arrival.dialogs.has(dialog)) return;
  arrival.armed = false;
  arrival.inputs += 1;
}

function endArrival(arrival: Arrival, superseded: boolean) {
  if (arrival.ended) return;
  arrival.ended = true;
  arrival.superseded = superseded;
  cancelAnimationFrame(arrival.frame);
  arrival.frame = 0;
  if (current !== arrival) return;
  current = undefined;
  window.removeEventListener("pointerdown", onInput, true);
  window.removeEventListener("keydown", onInput, true);
  window.removeEventListener("popstate", noteMove);
}

/**
 * The address or the chosen terminal changed. After a key or a pointer of
 * the owner's since the action's last step, that is the owner's own move:
 * the action is superseded for good (review B42). The action's own steps
 * run armed, so what they open stays theirs.
 */
export function noteMove(): void {
  const arrival = current;
  if (arrival && !arrival.armed) endArrival(arrival, true);
}

/** What the action and what it started carry along (see the top). */
export interface ArrivalTicket {
  /**
   * Runs a step of the action that comes after a reply or a wait. A
   * superseded action's step neither runs nor focuses; what the step
   * opens is the action's own.
   */
  act(step: () => void): void;
  /** Keeps the ticket until the returned call: a request of the action. */
  hold(): () => void;
  /** The owner's keys and pointers so far, for `stale`. */
  mark(): number;
  /** Superseded, or the owner pressed or typed since `mark`. */
  stale(mark: number): boolean;
}

function ticketOf(arrival: Arrival): ArrivalTicket {
  return {
    act(step) {
      if (arrival.superseded) return;
      if (!arrival.ended && movedOn(arrival)) {
        endArrival(arrival, true);
        return;
      }
      if (arrival.ended) {
        step();
        return;
      }
      arrival.armed = true;
      step();
      arrival.own = placeNow();
      arrival.frames = 0;
      schedule(arrival);
    },
    hold() {
      arrival.holds += 1;
      let open = true;
      return () => {
        if (!open) return;
        open = false;
        arrival.holds -= 1;
        if (arrival.holds === 0) schedule(arrival);
      };
    },
    mark: () => arrival.inputs,
    stale: (mark) =>
      arrival.superseded || arrival.inputs !== mark || movedOn(arrival),
  };
}

/**
 * The palette runs an action: its ticket, which supersedes the one before.
 * The palette runs the action itself through the ticket's `act`.
 */
export function beginArrival(): ArrivalTicket {
  if (current) endArrival(current, true);
  const here = placeNow();
  const arrival: Arrival = {
    from: here,
    own: here,
    armed: true,
    inputs: 0,
    superseded: false,
    ended: false,
    frames: 0,
    holds: 0,
    pending: [],
    dialogs: new Set(document.querySelectorAll("dialog[open]")),
    frame: 0,
  };
  current = arrival;
  window.addEventListener("pointerdown", onInput, true);
  window.addEventListener("keydown", onInput, true);
  // The app's links to a section move through `popstate`.
  window.addEventListener("popstate", noteMove);
  schedule(arrival);
  return ticketOf(arrival);
}

/**
 * The ticket of the palette action under way, while it acts: none outside
 * one, or once the owner pressed or typed after its last step.
 */
export function arrivalTicket(): ArrivalTicket | undefined {
  const arrival = current;
  return arrival?.armed ? ticketOf(arrival) : undefined;
}

/**
 * The control the action means to leave the focus on, and a view's own
 * late read the focus waits for (up to 15 s); outside an arrival, nothing.
 */
export function expectArrival(expected: {
  target?: () => HTMLElement | null | undefined;
  pending?: () => boolean;
}): void {
  const arrival = current;
  if (!arrival) return;
  if (expected.target) arrival.target = expected.target;
  if (expected.pending)
    arrival.pending.push({
      check: expected.pending,
      until: performance.now() + pendingMs,
    });
  schedule(arrival);
}

/**
 * The action opened a project as it was left, which is an ordinary
 * opening: only a tab it chooses there afterwards is the arrival's move.
 */
export function rebaseArrival(): void {
  const arrival = current;
  if (!arrival) return;
  arrival.from = placeNow();
  arrival.own = arrival.from;
  arrival.placed = undefined;
}

/** A palette action has taken the owner to another project tab. */
export function arriving(): boolean {
  const arrival = current;
  if (!arrival?.armed) return false;
  const here = placeNow();
  return !samePlace(here, arrival.from) && onProject(here);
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
