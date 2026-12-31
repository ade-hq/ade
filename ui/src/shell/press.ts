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
  let key: string | undefined;
  const endIn = (ms: number) => {
    clearTimeout(timer);
    timer = setTimeout(() => setPressed(false), ms);
  };
  const lifted = () => endIn(CLICK_WAIT_MS);
  // A task later, when the click's own `change` has been handled.
  const ended = () => {
    key = undefined;
    endIn(0);
  };
  const releasedKey = (event: KeyboardEvent) => {
    if (event.key === key) ended();
  };
  window.addEventListener("pointerup", lifted, true);
  window.addEventListener("pointercancel", ended, true);
  window.addEventListener("click", ended, true);
  window.addEventListener("keyup", releasedKey, true);
  // The release can go to another window. Not captured: a field's own blur is no end of a press.
  window.addEventListener("blur", ended);
  onCleanup(() => {
    clearTimeout(timer);
    window.removeEventListener("pointerup", lifted, true);
    window.removeEventListener("pointercancel", ended, true);
    window.removeEventListener("click", ended, true);
    window.removeEventListener("keyup", releasedKey, true);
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
      key = undefined;
      clearTimeout(timer);
      setPressed(true);
    },
    key: (event: KeyboardEvent) => {
      if (event.repeat || (event.key !== " " && event.key !== "Enter")) return;
      key = event.key;
      clearTimeout(timer);
      setPressed(true);
    },
    hold,
  };
}

/** A held Enter cannot authorize work on terms that appeared during that press. */
export function requireFreshEnter(element: HTMLElement): void {
  element.addEventListener(
    "keydown",
    (event) => {
      if (event.key !== "Enter" || !event.repeat) return;
      const target = event.target;
      if (
        target instanceof HTMLTextAreaElement ||
        (target instanceof HTMLElement && target.isContentEditable)
      )
        return;
      event.preventDefault();
      event.stopPropagation();
    },
    true,
  );
}
