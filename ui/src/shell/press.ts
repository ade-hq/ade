import { createMemo, createSignal, onCleanup } from "solid-js";

/** A finger's click can come this long after the finger is lifted. */
const CLICK_WAIT_MS = 400;

/** `read`, with its value held while a press lasts. */
export type Hold = <T>(read: () => T) => () => T;

/**
 * A press lands on what it began on. A browser drops the click when the form
 * moves between pointer-down and pointer-up, so what the form reads meanwhile
 * is drawn after the press.
 */
export function createPress() {
  const [pressed, setPressed] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  const endIn = (ms: number) => {
    clearTimeout(timer);
    timer = setTimeout(() => setPressed(false), ms);
  };
  const lifted = () => endIn(CLICK_WAIT_MS);
  // A task later, when the click's own `change` has been handled.
  const ended = () => endIn(0);
  window.addEventListener("pointerup", lifted, true);
  window.addEventListener("pointercancel", ended, true);
  window.addEventListener("click", ended, true);
  // The release can go to another window. Not captured: a field's own blur is no end of a press.
  window.addEventListener("blur", ended);
  onCleanup(() => {
    clearTimeout(timer);
    window.removeEventListener("pointerup", lifted, true);
    window.removeEventListener("pointercancel", ended, true);
    window.removeEventListener("click", ended, true);
    window.removeEventListener("blur", ended);
  });
  const hold: Hold = <T>(read: () => T) => {
    const held = createMemo<{ value: T }>(
      (last) => (last && pressed() ? last : { value: read() }),
      { equals: (a, b) => a.value === b.value },
    );
    return () => held().value;
  };
  return {
    /** The form's `onPointerDown`. */
    begin: (event: PointerEvent) => {
      if (event.button !== 0) return;
      clearTimeout(timer);
      setPressed(true);
    },
    hold,
  };
}

/** Keep what a button showed at pointer-down, even if its layout hold ends first. */
export function createPointerPress<T>(read: () => T) {
  let down:
    { button: EventTarget | null; pointer: number; value: T } | undefined;
  function cancel(event: PointerEvent) {
    if (down?.pointer === event.pointerId) clear();
  }
  function clear() {
    down = undefined;
    window.removeEventListener("pointercancel", cancel, true);
  }
  onCleanup(clear);
  return {
    begin(event: PointerEvent) {
      if (event.button !== 0) return;
      down = {
        button: event.currentTarget,
        pointer: event.pointerId,
        value: read(),
      };
      window.addEventListener("pointercancel", cancel, true);
    },
    take(event: MouseEvent) {
      if (!event.detail || !down || down.button !== event.currentTarget) return;
      const { value } = down;
      clear();
      return value;
    },
  };
}
