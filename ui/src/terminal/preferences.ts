import { createSignal } from "solid-js";

/** A switch this device remembers, off until it is turned on. */
function deviceSwitch(key: string) {
  function saved(): boolean {
    try {
      return localStorage.getItem(key) === "true";
    } catch {
      return false;
    }
  }
  const [enabled, select] = createSignal(saved());
  function set(value: boolean): void {
    select(value);
    try {
      localStorage.setItem(key, String(value));
    } catch {
      // Keep the preference for this window if storage is unavailable.
    }
  }
  return [enabled, set] as const;
}

export const [screenReaderMode, setScreenReaderMode] = deviceSwitch(
  "ade.ui.terminal-screen-reader.v1",
);

/** Mac-2: Option sends ESC before the key instead of typing its character. */
export const [optionAsMeta, setOptionAsMeta] = deviceSwitch(
  "ade.ui.terminal-option-as-meta.v1",
);
