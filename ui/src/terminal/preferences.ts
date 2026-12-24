import { createSignal } from "solid-js";
import { textSizes, type TextSize } from "./size";

/** A choice this device remembers; `read` gives the usual one for `null`. */
function deviceChoice<T extends string | number | boolean>(
  key: string,
  read: (saved: string | null) => T,
) {
  function saved(): T {
    try {
      return read(localStorage.getItem(key));
    } catch {
      return read(null);
    }
  }
  const [choice, select] = createSignal({ value: saved() });
  function set(value: T): void {
    select({ value });
    try {
      localStorage.setItem(key, String(value));
    } catch {
      // Keep the preference for this window if storage is unavailable.
    }
  }
  return [() => choice().value, set] as const;
}

/** A switch this device remembers, off until it is turned on. */
const deviceSwitch = (key: string) =>
  deviceChoice(key, (saved) => saved === "true");

export const [screenReaderMode, setScreenReaderMode] = deviceSwitch(
  "ade.ui.terminal-screen-reader.v1",
);

/** Mac-2: Option sends ESC before the key instead of typing its character. */
export const [optionAsMeta, setOptionAsMeta] = deviceSwitch(
  "ade.ui.terminal-option-as-meta.v1",
);

/** ADE-463: the size of the text in terminals, in percent of the usual one. */
export const [terminalSize, setTerminalSize] = deviceChoice<TextSize>(
  "ade.ui.terminal-size.v1",
  (saved) => textSizes.find((size) => String(size) === saved) ?? 100,
);

/** ADE-463: the font of terminals; empty for the bundled one. */
export const [terminalFont, setTerminalFont] = deviceChoice<string>(
  "ade.ui.terminal-font.v1",
  (saved) => saved ?? "",
);
