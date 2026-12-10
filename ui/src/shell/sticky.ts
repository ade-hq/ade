// ADE-73 review B3: on a phone the app bar and the project's header stick to
// the top. Their heights go into custom properties on the root: the project's
// header sits under the bar, and the document's scroll padding keeps what a
// scroll brings into view below both.
import { onCleanup } from "solid-js";

/** Which element last wrote each property; a detached one clears its own. */
const writers = new Map<string, HTMLElement>();

/**
 * Keeps `property` on the root at `element`'s height while it is in the
 * document. Call it where `onCleanup` applies (in `onSettled`).
 */
export function measureSticky(element: HTMLElement, property: string) {
  const root = document.documentElement;
  let frame = 0;
  let written = "";
  const clear = () => {
    if (writers.get(property) !== element) return;
    writers.delete(property);
    written = "";
    root.style.removeProperty(property);
  };
  // Written in the next frame, never inside the observer's own callback, and
  // only when it changed: a style change there would resize observed boxes
  // and end the observer's loop with undelivered notifications.
  const write = () => {
    frame = 0;
    const height = element.isConnected
      ? element.getBoundingClientRect().height
      : 0;
    if (height <= 0) return clear();
    const value = `${height}px`;
    if (value === written && writers.get(property) === element) return;
    writers.set(property, element);
    written = value;
    root.style.setProperty(property, value);
  };
  const observer = new ResizeObserver(() => {
    if (!frame) frame = requestAnimationFrame(write);
  });
  observer.observe(element);
  onCleanup(() => {
    observer.disconnect();
    if (frame) cancelAnimationFrame(frame);
    clear();
  });
}
