// For one event: the page moves between a press and its release, so the release lands beside the
// control and the browser gives the click to their common parent. The control gets that click.

/** A mouse that goes further than this between the press and the release has left on purpose. */
const LEFT_PX = 4;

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

interface Press {
  control: Element;
  meaning: string;
  /** Where the pointer was in the window, and in the control. */
  x: number;
  y: number;
  left: number;
  top: number;
}

function pressOf(event: PointerEvent): Press | undefined {
  // Where the click of a finger goes when the page moves is not known yet.
  if (event.button !== 0 || event.pointerType === "touch") return;
  const control =
    event.target instanceof Element && event.target.closest(controls);
  if (!control) return;
  const { clientX: x, clientY: y } = event;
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

/** Probe, never merged: "absent" has no mend, "always" asks nothing. */
const broken = () => (window as unknown as { ADE_BREAK?: string }).ADE_BREAK;

/** Once, before the app draws: this has to see a click before every other listener does. */
export function keepMovedPresses(): void {
  if (broken() === "absent") return;
  let press: Press | undefined;
  let released: Press | undefined;
  window.addEventListener(
    "pointerdown",
    (event) => {
      released = undefined;
      press = pressOf(event);
    },
    true,
  );
  window.addEventListener("pointercancel", () => (press = undefined), true);
  window.addEventListener(
    "pointerup",
    () => {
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
      const made = released;
      if (!made || !event.isTrusted) return;
      released = undefined;
      if (event.composedPath().includes(made.control)) return;
      if (
        broken() !== "always" &&
        Math.hypot(event.clientX - made.x, event.clientY - made.y) > LEFT_PX
      )
        return;
      if (broken() !== "always" && !stillThere(made)) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      // The same click with its count and its keys, on the control.
      made.control.dispatchEvent(new MouseEvent("click", event));
    },
    true,
  );
}
