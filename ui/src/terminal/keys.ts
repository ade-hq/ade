// ADE-459: the keys the terminal takes before xterm.js does. xterm builds a
// Ctrl or Alt letter from keyCode, and WebKitGTK gives keyCode 0 to a letter
// that is not Latin, so in a Russian layout Ctrl+C sent nothing.
import { keyLetter, type KeyLike } from "../actions/keys";
import type { Platform } from "../actions/types";
import type { Common_Waits } from "../ipc/wire.generated";
import type { SizeKey } from "./size";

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

/**
 * ADE-463: Ctrl (⌘ on a Mac) with plus, minus or 0 is the size of the text. xterm
 * sends nothing for them. Ctrl+Shift+minus gives `_` and stays the program's:
 * shells and editors undo with it.
 */
export function sizeKey(
  event: KeyLike,
  platform: Platform,
): SizeKey | undefined {
  const held = platform === "mac" ? event.metaKey : event.ctrlKey;
  const other = platform === "mac" ? event.ctrlKey : event.metaKey;
  if (!held || other || event.altKey || event.getModifierState?.("AltGraph"))
    return undefined;
  // Plus stands over `=` on most layouts, with Shift or without.
  if (event.key === "+" || event.key === "=") return "larger";
  if (event.key === "-") return "smaller";
  // A French digit row gives 0 only with Shift.
  return event.key === "0" || (event.code === "Digit0" && !event.shiftKey)
    ? "usual"
    : undefined;
}

/** ADE-722: the keys a phone shows under an agent's question, in their order. */
export const questionKeys = [
  "1",
  "2",
  "3",
  "4",
  "Esc",
  "↑",
  "↓",
  "Enter",
] as const;
export type QuestionKey = (typeof questionKeys)[number];

/** What xterm sends for the key; an arrow follows the program's cursor mode. */
export function questionKeyData(
  key: QuestionKey,
  applicationCursor: boolean,
): string {
  const arrow = applicationCursor ? "\x1bO" : "\x1b[";
  switch (key) {
    case "Esc":
      return "\x1b";
    case "Enter":
      return "\r";
    case "↑":
      return `${arrow}A`;
    case "↓":
      return `${arrow}B`;
    default:
      return key;
  }
}

const askedInTerminal: ReadonlySet<Common_Waits["reason"]> = new Set([
  "permission",
  "question",
  "hooks_question",
] as const);

/** The client itself asks in its terminal, so a key there can answer it. */
export function asksInTerminal(waits: Common_Waits | undefined): boolean {
  return waits !== undefined && askedInTerminal.has(waits.reason);
}

/** A second tap of a key this soon after the first is the same press. */
const DOUBLE_TAP_MS = 500;

/** A key of the row, or a button that answers the question over it. */
type Tap = QuestionKey | "answer";

/**
 * Which taps on the keys under a question go out. A double tap, or a tap that
 * meets a new question under the finger, must not answer that question. That
 * holds for the second tap on an answer too, whichever key or button the next
 * question has put there. The row goes and comes with the questions, so this
 * outlives it.
 */
export function questionTaps() {
  const began = new Map<Tap, string | undefined>();
  const tapped = new Map<Tap, number>();
  return {
    /** The finger is down on the key, while the tab waits with `wait`. */
    begin(key: Tap, wait: string | undefined) {
      began.set(key, wait);
    },
    /** The tap at `at` ms is over: whether its key goes out. */
    goesOut(key: Tap, wait: string | undefined, at: number): boolean {
      // A screen reader's or a keyboard's press has no finger before it.
      const same = !began.has(key) || began.get(key) === wait;
      began.delete(key);
      const last = Math.max(
        tapped.get(key) ?? -Infinity,
        tapped.get("answer") ?? -Infinity,
      );
      // A tap held back counts too: the third of a quick row stays in as well.
      tapped.set(key, at);
      const repeats = key === "↑" || key === "↓";
      return same && (repeats || at - last >= DOUBLE_TAP_MS);
    },
  };
}
