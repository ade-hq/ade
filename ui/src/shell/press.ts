import { createMemo, createSignal, onCleanup } from "solid-js";

/** A finger's click can come this long after the finger is lifted. */
const CLICK_WAIT_MS = 400;

/** A held Enter must not confirm a start the next time it reaches the form. */
export function dropRepeatedEnter(event: KeyboardEvent) {
  if (
    event.key !== "Enter" ||
    !event.repeat ||
    event.isComposing ||
    event.defaultPrevented
  )
    return;
  const target = event.target;
  if (
    !(target instanceof HTMLElement) ||
    target.isContentEditable ||
    target.closest(
      'textarea, select, [role="listbox"], [aria-haspopup="listbox"][aria-expanded="true"]',
    )
  )
    return;
  if (
    event.currentTarget instanceof HTMLFormElement &&
    !(
      target instanceof HTMLInputElement ||
      target.closest('button[type="submit"]')
    )
  )
    return;
  event.preventDefault();
  event.stopPropagation();
}

/** `read`, with its value held while a press lasts. */
export type Hold = (<T>(read: () => T) => () => T) & {
  live?: <T>(read: () => T) => T;
};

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
  let readingLive = false;
  const live = <T>(read: () => T): T => {
    const previous = readingLive;
    readingLive = true;
    try {
      return read();
    } finally {
      readingLive = previous;
    }
  };
  const hold: Hold = <T>(read: () => T) => {
    const held = createMemo<{ value: T }>(
      (last) => (last && pressed() ? last : { value: read() }),
      { equals: (a, b) => a.value === b.value },
    );
    return () => (readingLive ? read() : held().value);
  };
  hold.live = live;
  return {
    /** The form's `onPointerDown`. */
    begin: (event: PointerEvent) => {
      if (event.button !== 0) return;
      clearTimeout(timer);
      setPressed(true);
    },
    hold,
    live,
  };
}

/** An activation may only use the terms shown at the beginning of its press. */
export function createPointerPress<T>(
  read: () => T,
  live = read,
  expectedAccount?: (value: T) => string | null | undefined,
) {
  let down:
    | { button: EventTarget | null; pointer?: number; value: T; terms: string }
    | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const snapshot = (value: T) => JSON.stringify(value) ?? "";
  function clear() {
    down = undefined;
    clearTimeout(timer);
    window.removeEventListener("pointerdown", clear, true);
    window.removeEventListener("pointerup", lifted, true);
    window.removeEventListener("pointercancel", cancel, true);
    window.removeEventListener("blur", clear);
  }
  function lifted(event: PointerEvent) {
    if (down?.pointer !== event.pointerId) return;
    clearTimeout(timer);
    timer = setTimeout(clear, CLICK_WAIT_MS);
  }
  function cancel(event: PointerEvent) {
    if (down?.pointer === event.pointerId) clear();
  }
  function record(button: EventTarget | null, pointer?: number) {
    clear();
    const value = read();
    down = { button, pointer, value, terms: snapshot(value) };
    window.addEventListener("pointerdown", clear, true);
    window.addEventListener("pointerup", lifted, true);
    window.addEventListener("pointercancel", cancel, true);
    window.addEventListener("blur", clear);
  }
  function begin(event: PointerEvent) {
    if (event.button === 0) record(event.currentTarget, event.pointerId);
  }
  function key(event: KeyboardEvent) {
    if (event.key !== " " && event.key !== "Enter") return;
    if (event.repeat) event.preventDefault();
    else record(event.currentTarget);
  }
  function take(event: MouseEvent) {
    const pressed = down?.button === event.currentTarget ? down : undefined;
    clear();
    if (event.detail > 1) return;
    if (
      event.detail
        ? pressed?.pointer === undefined
        : pressed?.pointer !== undefined
    )
      return;
    return pressed;
  }
  function accept(event: MouseEvent) {
    const pressed = take(event);
    if (event.detail && !pressed) return false;
    const shown = snapshot(read());
    if (pressed && pressed.terms !== shown) return false;
    const current = live();
    if (shown === snapshot(current)) return true;
    if (pressed?.pointer === undefined || !expectedAccount) return false;
    const before = expectedAccount(pressed.value);
    const after = expectedAccount(current);
    // Send the still-held request with its original expect_account_id. The
    // core can tell the person about the changed account without starting it.
    return Boolean(before && after && before !== after);
  }
  onCleanup(clear);
  return {
    begin,
    key,
    /** Used by an existing caller that compares its own terms. */
    take: (event: MouseEvent) => take(event)?.value,
    accept,
    /** On a submit button, cancel the click before it reaches the form. */
    submit: {
      onPointerDown: begin,
      onKeyDown: key,
      onClick: (event: MouseEvent) => {
        if (!accept(event)) event.preventDefault();
      },
    },
  };
}
