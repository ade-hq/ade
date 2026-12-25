// The first press on a window that waits for the connection only takes it over
// (ADE-748). The connection can come between the press and its release, and what
// was pressed would then start on it. So whatever a press asks the core for is
// refused when the press began while the window waited.

/** A finger's click can come this long after the finger is lifted (shell/press.ts). */
const CLICK_WAIT_MS = 400;
/** What a press began may read first and act later, on a slow link too. */
const FOLLOWS_MS = 5_000;

/**
 * `waits`: another window has the connection, or this one is only getting it.
 * `refuse` is told when acting requests are to be refused and when no more.
 */
export function watchPresses(
  window: EventTarget,
  waits: () => boolean,
  refuse: (on: boolean) => void,
): () => void {
  let refusing = false;
  let dragged = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const allow = () => {
    clearTimeout(timer);
    if (!refusing) return;
    refusing = false;
    refuse(false);
  };
  /** Released while the window still waits, it had no connection to act on. */
  const over = () => {
    if (waits()) allow();
    else timer = setTimeout(allow, FOLLOWS_MS);
  };
  const endIn = (ms: number) => {
    if (!refusing) return;
    clearTimeout(timer);
    timer = setTimeout(over, ms);
  };
  const began = (event: Event) => {
    // A key that is held down is still the same press.
    if ((event as Partial<KeyboardEvent>).repeat) return;
    dragged = false;
    if (!waits()) {
      allow();
      return;
    }
    clearTimeout(timer);
    refusing = true;
    refuse(true);
  };
  const listeners: Record<string, (event: Event) => void> = {
    pointerdown: began,
    keydown: began,
    pointerup: () => endIn(CLICK_WAIT_MS),
    // A drag cancels the pointer and goes on to its own end.
    dragstart: () => (dragged = true),
    pointercancel: () => {
      if (!dragged) endIn(0);
    },
    dragend: () => endIn(0),
    // A task later: the click's own handlers have run by then.
    click: () => endIn(0),
    keyup: () => endIn(0),
  };
  for (const [type, listener] of Object.entries(listeners))
    window.addEventListener(type, listener, true);
  return () => {
    for (const [type, listener] of Object.entries(listeners))
      window.removeEventListener(type, listener, true);
    allow();
  };
}
