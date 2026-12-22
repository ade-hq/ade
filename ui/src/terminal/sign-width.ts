import { Unicode11Addon } from "@xterm/addon-unicode11";
import type { Terminal } from "@xterm/xterm";

/**
 * Emoji take two cells, as the core's screen and the agents count them. By
 * xterm's own Unicode 6 table they take one, and what a program then writes at
 * a column lands beside its place (ADE-434).
 */
export function useWideSigns(terminal: Terminal): void {
  // Without this option xterm throws on `unicode`, which it calls proposed.
  terminal.options.allowProposedApi = true;
  terminal.loadAddon(new Unicode11Addon());
  terminal.unicode.activeVersion = "11";
}
