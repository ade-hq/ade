import { createSignal } from "solid-js";

const key = "ade.ui.terminal-screen-reader.v1";

function savedScreenReaderMode(): boolean {
  try {
    return localStorage.getItem(key) === "true";
  } catch {
    return false;
  }
}

const [screenReaderMode, selectScreenReaderMode] = createSignal(
  savedScreenReaderMode(),
);
export { screenReaderMode };

export function setScreenReaderMode(enabled: boolean): void {
  selectScreenReaderMode(enabled);
  try {
    localStorage.setItem(key, String(enabled));
  } catch {
    // Keep the preference for this window if storage is unavailable.
  }
}
