// ADE-461: xterm.js 6.1 takes every touch on its rows to scroll with it, and a
// browser makes no mouse events of a touch the page has taken. So a tap would
// not focus the terminal, which opens a phone's keyboard, nor reach a link or
// an agent that reads the mouse. This gives a tap its mouse events back.

/** A finger that goes further or stays longer than this does not tap. */
const TAP_PX = 10;
const TAP_MS = 700;

/** What a browser makes of a tap, in its order, with the buttons held. */
const tapEvents = [
  ["mousemove", 0],
  ["mousedown", 1],
  ["mouseup", 0],
  ["click", 0],
] as const;

/**
 * What xterm sends its rows for a finger's move, and then for each frame that
 * they run on after a quick lift. An undocumented name, read in 6.1.0-beta.340:
 * "stops rows that run on" in terminal-keys.spec.ts turns red if it changes.
 */
const MOVED = "-xterm-gesturechange";

/**
 * Call it once the terminal is open: xterm's own listeners on the document have
 * to come first, for they decide whether the touch is taken. `mayScroll` says
 * whether a finger may scroll now, as it does for the wheel. `takeTap` is asked
 * before anybody else hears of a tap, and answers whether the tap was its own.
 */
export function handleTouch(
  screen: HTMLElement,
  mayScroll: () => boolean,
  takeTap: (x: number, y: number) => boolean,
): () => void {
  const page = screen.ownerDocument;
  let tap: { id: number; x: number; y: number; at: number } | undefined;
  /** Set from a move of the rows until the next frame, which may move them on. */
  let moving = 0;

  function onMoved() {
    cancelAnimationFrame(moving);
    moving = requestAnimationFrame(() => (moving = 0));
  }

  function onStart(event: TouchEvent) {
    // A finger on rows that still run on stops them, and does not tap.
    const touch =
      event.touches.length === 1 && !moving ? event.touches[0] : undefined;
    tap = touch && {
      id: touch.identifier,
      x: touch.clientX,
      y: touch.clientY,
      at: event.timeStamp,
    };
  }

  function onMove(event: TouchEvent) {
    const touch = event.changedTouches[0];
    if (
      tap &&
      touch &&
      Math.hypot(touch.clientX - tap.x, touch.clientY - tap.y) > TAP_PX
    )
      tap = undefined;
    // xterm hears it on the document, and asks nobody before it scrolls.
    if (!mayScroll()) event.stopPropagation();
  }

  function onCancel() {
    tap = undefined;
  }

  function onEnd(event: TouchEvent) {
    const start = tap;
    tap = undefined;
    const touch = event.changedTouches[0];
    if (
      !start ||
      touch?.identifier !== start.id ||
      event.timeStamp - start.at > TAP_MS ||
      // Another finger is still down, on the rows or beside them.
      event.touches.length > 0
    )
      return;
    if (takeTap(touch.clientX, touch.clientY)) {
      event.preventDefault();
      return;
    }
    // Nobody took the touch: the browser makes the mouse events itself.
    if (!event.defaultPrevented) return;
    for (const [type, buttons] of tapEvents)
      screen.dispatchEvent(
        new MouseEvent(type, {
          bubbles: true,
          cancelable: true,
          composed: true,
          view: page.defaultView,
          detail: type === "mousemove" ? 0 : 1,
          clientX: touch.clientX,
          clientY: touch.clientY,
          screenX: touch.screenX,
          screenY: touch.screenY,
          buttons,
        }),
      );
  }

  screen.addEventListener(MOVED, onMoved);
  screen.addEventListener("touchstart", onStart, { passive: true });
  screen.addEventListener("touchmove", onMove, { passive: true });
  screen.addEventListener("touchcancel", onCancel);
  page.addEventListener("touchend", onEnd);
  return () => {
    cancelAnimationFrame(moving);
    screen.removeEventListener(MOVED, onMoved);
    screen.removeEventListener("touchstart", onStart);
    screen.removeEventListener("touchmove", onMove);
    screen.removeEventListener("touchcancel", onCancel);
    page.removeEventListener("touchend", onEnd);
  };
}
