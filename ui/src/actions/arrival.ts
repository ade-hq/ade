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
//   action started on (or another section of «Агенты», review B45), the
//   destination's views focus and scroll through `focusQuietly` and
//   `revealQuietly`, which never scroll: the page and its tab bar stay where
//   they were. The focus then ends inside the destination panel, in the
//   part of it on screen when the panel has parts (`data-panel-part`, as
//   «Роли» among the sections of «Агенты»): on what the destination focused
//   itself, else on the action's own target when it can take the focus,
//   else on the part's heading.
// - The address names the destination at once, but the page can show it
//   later: Solid holds a change whose new content still loads (the code of
//   a lazy view, as the first opening of «Терминалы» needs) and shows the
//   tab before until it is in. The focus settles once the page shows the
//   destination, in the same task as the change (reviews B33, B37).
// An action that stays on its tab, a plain opening of a project, and
// navigation that does not come from the palette keep their own focus and
// scroll.
import { isRendered } from "../format";

/** Where the address puts the owner. */
interface Place {
  section: string;
  project: string;
  tab: string;
  /** The section of «Агенты» (navigation.ts), «Роли» when none. */
  team: string;
}

function placeNow(): Place {
  const params = new URLSearchParams(location.search);
  return {
    section: params.get("section") ?? "",
    project: params.get("project") ?? "",
    tab: params.get("tab") ?? "",
    team: params.get("team") ?? "",
  };
}

const samePlace = (a: Place, b: Place) =>
  a.section === b.section &&
  a.project === b.project &&
  a.tab === b.tab &&
  a.team === b.team;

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
  /** The Enter that chose the palette action. */
  enter?: {
    downAt: number;
    upAt?: number;
    repeated?: boolean;
    waitingForStart?: boolean;
  };
  /** App-initiated history traversals still waiting for their popstate. */
  historyMoves: number;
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
  /** Until when the focus waits for the page to show the destination. */
  showBy: number;
  /** Looks for the destination on every change of the page while it waits. */
  watch?: MutationObserver;
}

let current: Arrival | undefined;

/** Frames the destination has to focus something of its own. */
const settleFrames = 4;
/** The longest wait for a view's own late read (`expectArrival`). */
const pendingMs = 15000;
/** The longest wait for the page to show where the address points. */
const showMs = 10000;

/** A choosing Enter released within 500 ms is a tap unless it repeated. */
const startEnterHoldMs = 500;

const controls =
  'a[href], button, input, select, textarea, [tabindex]:not([tabindex="-1"])';

/**
 * The element can take the focus and does something with it, or will once
 * the answer it waits for is in (`aria-busy`).
 */
function usable(element: HTMLElement): boolean {
  return (
    isRendered(element) &&
    !element.matches(
      ':disabled, [aria-disabled="true"]:not([aria-busy="true"])',
    ) &&
    (element.tabIndex >= 0 || element.hasAttribute("tabindex"))
  );
}

/** The project page on screen. */
function shownPage(): HTMLElement | undefined {
  return [...document.querySelectorAll<HTMLElement>(".project-page")].find(
    isRendered,
  );
}

/** The panel of the project tab on screen. */
function shownPanel(): HTMLElement | null {
  const panel = shownPage()?.querySelector<HTMLElement>(
    ".project-panel:not([hidden])",
  );
  return panel && isRendered(panel) ? panel : null;
}

/**
 * The page shows the project and the tab the address names. The project's
 * page names its project (`data-project-page`, ProjectPage), and a panel's
 * id ends with its tab (`createProjectTabs`).
 */
function placeShown(place: Place): boolean {
  const panel = shownPanel();
  return (
    shownPage()?.dataset.projectPage === place.project &&
    panel !== null &&
    panel.id.endsWith(`-panel-${place.tab || "overview"}`)
  );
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

/**
 * The part of the panel on screen, when the panel shows one of its parts at
 * a time (`data-panel-part`): «Роли» among the sections of «Агенты», whose
 * links stay above them (review B45). Else the whole panel.
 */
function shownPart(panel: HTMLElement): HTMLElement {
  return (
    [...panel.querySelectorAll<HTMLElement>("[data-panel-part]")].find(
      isRendered,
    ) ?? panel
  );
}

/** Puts the focus inside the destination panel without a scroll. */
function settle(arrival: Arrival) {
  const panel = shownPanel();
  if (!panel) return;
  const part = shownPart(panel);
  const active = document.activeElement;
  if (
    active instanceof HTMLElement &&
    active !== arrival.placed &&
    part.contains(active) &&
    usable(active)
  )
    return;
  const target = arrival.target?.();
  if (target && part.contains(target) && usable(target)) {
    target.focus({ preventScroll: true });
    if (document.activeElement === target) {
      arrival.placed = undefined;
      return;
    }
  }
  if (arrival.placed && active === arrival.placed && part.contains(active))
    return;
  const heading = headingOf(part);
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

/** What the action's step opens in its turn is the action's own. */
function follow(arrival: Arrival, here: Place) {
  if (!arrival.armed || samePlace(here, arrival.own)) return;
  arrival.own = here;
  arrival.frames = 0;
  arrival.showBy = performance.now() + showMs;
}

/**
 * Settles the focus in the destination once the page shows it; false while
 * it waits for that, up to `showMs` after the action's last step. While it
 * waits, each change of the page looks again, so the focus settles in the
 * task that shows the destination, before the browser drops the focus the
 * tab before held (reviews B33, B37).
 */
function land(arrival: Arrival, here: Place): boolean {
  // A dialog the action opened (a confirmation) keeps its own focus.
  if (
    !arrival.armed ||
    dialogOpened(arrival) ||
    samePlace(here, arrival.from) ||
    !onProject(here)
  ) {
    unwatch(arrival);
    return true;
  }
  if (!placeShown(here) && performance.now() < arrival.showBy) {
    watch(arrival);
    return false;
  }
  unwatch(arrival);
  settle(arrival);
  return true;
}

function watch(arrival: Arrival) {
  if (arrival.watch) return;
  const watching = new MutationObserver(() => {
    if (arrival.ended || arrival.watch !== watching) return;
    const here = placeNow();
    follow(arrival, here);
    if (!land(arrival, here)) return;
    // The destination's own frames start now.
    arrival.frames = 0;
    schedule(arrival);
  });
  watching.observe(document.body, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: ["hidden"],
  });
  arrival.watch = watching;
}

function unwatch(arrival: Arrival) {
  arrival.watch?.disconnect();
  arrival.watch = undefined;
}

function tick(arrival: Arrival) {
  arrival.frame = 0;
  if (arrival.ended) return;
  if (movedOn(arrival)) {
    endArrival(arrival, true);
    return;
  }
  const here = placeNow();
  follow(arrival, here);
  if (!land(arrival, here)) {
    // The destination's own frames start once the page shows it.
    arrival.frames = 0;
    schedule(arrival);
    return;
  }
  arrival.frames += 1;
  const now = performance.now();
  arrival.pending = arrival.pending.filter(
    (each) => now < each.until && each.check(),
  );
  if (
    arrival.frames < settleFrames ||
    dialogOpened(arrival) ||
    arrival.pending.length > 0
  )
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
  const enter = arrival.enter;
  if (
    enter?.waitingForStart &&
    enter.upAt === undefined &&
    event instanceof KeyboardEvent &&
    event.key === "Enter" &&
    event.repeat
  ) {
    enter.repeated = true;
    event.preventDefault();
    return;
  }
  if (enter) enter.waitingForStart = false;
  arrival.armed = false;
  arrival.inputs += 1;
}

function onKeyUp(event: KeyboardEvent) {
  const enter = current?.enter;
  if (enter && enter.upAt === undefined && event.key === "Enter")
    enter.upAt = performance.now();
}

function endArrival(arrival: Arrival, superseded: boolean) {
  if (arrival.ended) return;
  arrival.ended = true;
  arrival.superseded = superseded;
  cancelAnimationFrame(arrival.frame);
  arrival.frame = 0;
  unwatch(arrival);
  if (current !== arrival) return;
  current = undefined;
  window.removeEventListener("pointerdown", onInput, true);
  window.removeEventListener("keydown", onInput, true);
  window.removeEventListener("keyup", onKeyUp, true);
  window.removeEventListener("popstate", onHistory, true);
}

/** Cancels the current action's UI work when its app goes away. */
export function cancelArrival(): void {
  if (current) endArrival(current, true);
}

function onHistory(event: PopStateEvent) {
  // Browser history can move without sending input to the page. The app
  // also dispatches synthetic popstate events to sync its own navigation.
  if (event.isTrusted) {
    const arrival = current;
    if (!arrival) return;
    if (arrival.historyMoves === 0) {
      endArrival(arrival, true);
      return;
    }
    arrival.historyMoves -= 1;
  }
  noteMove();
}

/** Traverse an app-owned history entry and account for its asynchronous popstate. */
export function traverseHistory(delta: number): void {
  history.go(delta);
  if (current?.armed) current.historyMoves += 1;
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

/** The original choosing key while a waiting-role start is pending. */
export interface RoleStartEnter {
  state(): "down" | "held" | "tap";
  stop(): void;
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
  /** Counts repeats of the choosing Enter as a hold while Start waits. */
  watchStartEnter(): RoleStartEnter | undefined;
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
      arrival.showBy = performance.now() + showMs;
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
    watchStartEnter() {
      const enter = arrival.enter;
      if (!enter) return;
      enter.waitingForStart = true;
      return {
        state() {
          if (enter.repeated) return "held";
          if (enter.upAt !== undefined)
            return enter.upAt - enter.downAt <= startEnterHoldMs
              ? "tap"
              : "held";
          return performance.now() - enter.downAt >= startEnterHoldMs
            ? "held"
            : "down";
        },
        stop() {
          enter.waitingForStart = false;
        },
      };
    },
  };
}

/**
 * The palette runs an action: its ticket, which supersedes the one before.
 * The palette runs the action itself through the ticket's `act`.
 */
export function beginArrival(enterDownAt?: number): ArrivalTicket {
  cancelArrival();
  const here = placeNow();
  const arrival: Arrival = {
    from: here,
    own: here,
    armed: true,
    inputs: 0,
    enter: enterDownAt === undefined ? undefined : { downAt: enterDownAt },
    historyMoves: 0,
    superseded: false,
    ended: false,
    frames: 0,
    holds: 0,
    pending: [],
    dialogs: new Set(document.querySelectorAll("dialog[open]")),
    frame: 0,
    showBy: 0,
  };
  current = arrival;
  window.addEventListener("pointerdown", onInput, true);
  window.addEventListener("keydown", onInput, true);
  if (arrival.enter) window.addEventListener("keyup", onKeyUp, true);
  window.addEventListener("popstate", onHistory, true);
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
 * late read the focus waits for (up to 15 s). The returned check tells the
 * view whether it can still focus when its read arrives.
 */
export function expectArrival(expected: {
  target?: () => HTMLElement | null | undefined;
  pending?: () => boolean;
}): () => boolean {
  const arrival = current;
  const inputs = arrival?.inputs;
  const until = performance.now() + pendingMs;
  const active = () =>
    arrival !== undefined &&
    !arrival.ended &&
    arrival.inputs === inputs &&
    performance.now() < until;
  if (!arrival) return active;
  if (expected.target) arrival.target = expected.target;
  const pending = expected.pending;
  if (pending)
    arrival.pending.push({
      check: () => active() && pending(),
      until,
    });
  schedule(arrival);
  return active;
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
