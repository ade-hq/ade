// Which dialog keeps the page's shortcuts from running (ADE-281).
import { createSignal, onSettled } from "solid-js";

/**
 * An open dialog keeps its keys, and a shortcut does nothing under it. Only
 * the palette lets them through: its own chord closes it.
 */
export function dialogKeepsKeys(): boolean {
  const open = document.querySelector("dialog[open]");
  return open !== null && !open.classList.contains("command-palette");
}

/** `dialogKeepsKeys` as a signal, for what shows it while no key is pressed. */
export function watchDialogKeys(): () => boolean {
  const [kept, setKept] = createSignal(false);
  onSettled(() => {
    const look = () => {
      const now = dialogKeepsKeys();
      setKept(now);
      // Some dialogs leave the page without closing. The page's nodes, a
      // terminal's too, are watched only while a dialog can leave.
      observer.observe(document, {
        attributeFilter: ["open"],
        childList: now,
        subtree: true,
      });
    };
    const observer = new MutationObserver(look);
    look();
    return () => observer.disconnect();
  });
  return kept;
}
