// For one event: the page moves between a press and its release. A mouse then releases beside the
// control, and the browser gives the click to their common parent; a finger's click goes to whatever
// stands under it by then, another control too. The control that was pressed gets the click.

/** A mouse that goes further than this between the press and the release has left on purpose. */
const LEFT_PX = 4;
/**
 * The same for a finger, whose tap may drift: what Chromium itself still takes for a tap
 * (`max_touch_move_in_pixels_for_click_` in its gesture_configuration.h).
 */
const TRAVEL_PX = 15;
/**
 * A finger's record ends this long after the lift. In headless Chromium a tap's click follows the
 * lift within 10 ms (measured). A browser that waits for a second tap holds it for up to 350 ms
 * (Chrome and WebKit document 300 to 350), which our `width=device-width` pages do not ask for.
 */
const FINGER_MS = 1000;

const controls =
  'button, a[href], summary, label, input[type="checkbox"], input[type="radio"], [role="option"], [role="tab"], [role="switch"]';

const spoken = [
  "aria-label",
  "aria-pressed",
  "aria-expanded",
  "aria-checked",
  "aria-selected",
  "href",
];

/** What the control says of itself: a press answers this and nothing else. */
function meaning(control: Element): string {
  const field = control instanceof HTMLLabelElement ? control.control : control;
  return JSON.stringify([
    control.textContent,
    ...spoken.map((name) => control.getAttribute(name)),
    field instanceof HTMLInputElement && field.checked,
    control.parentElement instanceof HTMLDetailsElement &&
      control.parentElement.open,
  ]);
}

type Point = Pick<MouseEvent, "clientX" | "clientY">;

interface Finger extends Point {
  /** What it came down on, and the press of its control, if it came down on one. */
  on: Element;
  press: Press | undefined;
  /** Where and when it was lifted. A click before that is not its own. */
  lifted?: MouseEvent;
}

interface Press {
  control: Element;
  meaning: string;
  /** Where the pointer was in the window, and in the control. */
  x: number;
  y: number;
  left: number;
  top: number;
}

function controlOf(target: EventTarget | null): Element | undefined {
  return (target instanceof Element && target.closest(controls)) || undefined;
}

function pressOn(control: Element, { clientX: x, clientY: y }: Point): Press {
  const box = control.getBoundingClientRect();
  return {
    control,
    meaning: meaning(control),
    x,
    y,
    left: x - box.left,
    top: y - box.top,
  };
}

function pressOf(event: PointerEvent): Press | undefined {
  // A finger's press is kept apart: its click comes later, and goes elsewhere.
  if (event.button !== 0 || event.pointerType === "touch") return;
  const control = controlOf(event.target);
  return control && pressOn(control, event);
}

function fingerOf(event: PointerEvent): Finger | undefined {
  // A second finger leaves no record: what two fingers do stays the browser's.
  if (!event.isPrimary || !(event.target instanceof Element)) return;
  const control = controlOf(event.target);
  return {
    on: event.target,
    press: control && pressOn(control, event),
    clientX: event.clientX,
    clientY: event.clientY,
  };
}

/** Whether the click is the lifted finger's: not the keyboard's, a screen reader's or the page's. */
function isFingers(event: MouseEvent, lifted: MouseEvent): boolean {
  if (!event.isTrusted || event.timeStamp - lifted.timeStamp > FINGER_MS)
    return false;
  const { pointerType } = event as Partial<PointerEvent>;
  if (pointerType === "touch") return true;
  // WebKitGTK makes a mouse's press and click out of a tap, where the finger was lifted
  // (`webkitWebViewBaseTouchRelease`). Nothing makes a pen's out of one.
  return pointerType !== "pen" && apart(event, lifted) <= LEFT_PX;
}

/** The control itself, or its own label or field: a press of one is a press of the other. */
const isSame = (control: Element, other: Element) =>
  control === other ||
  (control instanceof HTMLLabelElement && control.control === other) ||
  (other instanceof HTMLLabelElement && other.control === control);

const apart = (one: Point, other: Point) =>
  Math.hypot(one.clientX - other.clientX, one.clientY - other.clientY);

/** Whether the same press would work on the control where it stands now. */
function stillThere({ control, left, top, ...press }: Press): boolean {
  const box = control.getBoundingClientRect();
  // Neither a removed control, nor an inert one, nor one under a dialog is found here.
  const found = document.elementFromPoint(box.left + left, box.top + top);
  return (
    control.contains(found) &&
    !control.matches(':disabled, [aria-disabled="true"]') &&
    meaning(control) === press.meaning
  );
}

/** The click stops here: no other listener hears it, and it does nothing of its own. */
function stop(event: Event) {
  event.preventDefault();
  event.stopImmediatePropagation();
}

/** A finger's click counts for the control it came down on, and for no other. */
function answerFinger(finger: Finger, lifted: Point, event: MouseEvent) {
  const { on, press, clientX, clientY } = finger;
  const clicked = controlOf(event.target);
  if (press && clicked && isSame(press.control, clicked)) return;
  // What it came down on is still there, and no control gets a press that was another's: the
  // browser's choice stands, its help for a near miss too.
  if (
    (!press || !clicked) &&
    document.elementFromPoint(clientX, clientY) === on
  )
    return;
  const own =
    press && apart(finger, lifted) <= TRAVEL_PX && stillThere(press)
      ? press.control
      : undefined;
  // A click on no control gives the focus or closes a backdrop, and stays the browser's.
  if (!own && !clicked) return;
  stop(event);
  own?.dispatchEvent(new MouseEvent("click", event));
}

/** Once, before the app draws: this has to see a click before every other listener does. */
export function keepMovedPresses(): void {
  let press: Press | undefined;
  let released: Press | undefined;
  // Kept until its click, a cancel or the next finger: a tap's click can come a task later.
  let finger: Finger | undefined;
  window.addEventListener(
    "pointerdown",
    (event) => {
      released = undefined;
      press = pressOf(event);
      if (event.pointerType === "touch") finger = fingerOf(event);
    },
    true,
  );
  window.addEventListener(
    "pointercancel",
    (event) => {
      press = undefined;
      // A finger that scrolls is taken by the browser, and presses nothing.
      if (event.pointerType === "touch") finger = undefined;
    },
    true,
  );
  window.addEventListener(
    "pointerup",
    (event) => {
      if (finger && event.pointerType === "touch" && event.isPrimary)
        finger.lifted = event;
      released = press;
      press = undefined;
      // The click of a mouse comes in the same task; a later one is another's.
      setTimeout(() => (released = undefined));
    },
    true,
  );
  window.addEventListener(
    "click",
    (event) => {
      const touched = finger;
      if (touched?.lifted && isFingers(event, touched.lifted)) {
        finger = released = undefined;
        answerFinger(touched, touched.lifted, event);
        return;
      }
      const made = released;
      if (!made || !event.isTrusted) return;
      released = undefined;
      if (event.composedPath().includes(made.control)) return;
      if (Math.hypot(event.clientX - made.x, event.clientY - made.y) > LEFT_PX)
        return;
      if (!stillThere(made)) return;
      stop(event);
      // The same click with its count and its keys, on the control.
      made.control.dispatchEvent(new MouseEvent("click", event));
    },
    true,
  );
}
