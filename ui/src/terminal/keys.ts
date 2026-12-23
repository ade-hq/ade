// ADE-459: the keys the terminal takes before xterm.js does. xterm builds a
// Ctrl or Alt letter from keyCode, and WebKitGTK gives keyCode 0 to a letter
// that is not Latin, so in a Russian layout Ctrl+C sent nothing.
import { keyLetter, type KeyLike } from "../actions/keys";
import type { Platform } from "../actions/types";

export type TerminalKey =
  /** Bytes for the program. */
  | { kind: "send"; data: string }
  /** The selection goes to the clipboard, nothing to the program. */
  | { kind: "copy" }
  /** The page pastes itself: the engine has no binding for this key. */
  | { kind: "paste" }
  /** The browser pastes; without text the agent gets the key (`agentPaste`). */
  | { kind: "agent-paste" };

/** Ctrl+V as a terminal sends it: the agent then reads a picture itself. */
export const agentPaste = "\x16";

/** A letter of another script; é or ş is Latin and xterm's to handle. */
function otherScript(key: string): boolean {
  return /^[\p{L}\p{M}]+$/u.test(key) && !/\p{Script=Latin}/u.test(key);
}

/** What a key press does instead of xterm's own handling, if anything. */
export function terminalKey(
  event: KeyLike,
  platform: Platform,
  agentRuns: boolean,
): TerminalKey | undefined {
  if (
    platform === "mac" ||
    event.metaKey ||
    // AltGr, Ctrl and Alt together, types a character.
    event.ctrlKey === event.altKey ||
    event.getModifierState?.("AltGraph")
  )
    return undefined;
  const letter = keyLetter(event);
  if (letter === undefined || letter === ",") return undefined;
  const mapped = otherScript(event.key);

  if (event.ctrlKey && event.shiftKey) {
    if (letter === "c") return { kind: "copy" };
    // Without a key code the engine's own Ctrl+Shift+V does not run.
    if (letter === "v" && mapped && event.keyCode === 0)
      return { kind: "paste" };
    return undefined;
  }
  if (event.ctrlKey && letter === "v" && agentRuns)
    return { kind: "agent-paste" };
  if (!mapped) return undefined;
  if (event.ctrlKey)
    return {
      kind: "send",
      data: String.fromCharCode(letter.charCodeAt(0) & 0x1f),
    };
  return {
    kind: "send",
    data: `\x1b${event.shiftKey ? letter.toUpperCase() : letter}`,
  };
}
