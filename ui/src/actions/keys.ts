// ADE-281: the app's key bindings per platform. Ctrl on Linux and Windows,
// ⌘ on macOS, where Ctrl+K stays the shell's (and a text field's delete to
// the end of the line). None of the bindings takes a byte from a shell: in
// xterm.js 6.0.0 Ctrl+Shift+letter and Ctrl+, send nothing, and ⌘+letter
// sends nothing but ⌘A (src/common/input/Keyboard.ts).
import type { Platform, ShortcutId, Surface } from "./types";

interface Chord {
  shift: boolean;
  /** A lowercase Latin letter or «,». */
  key: string;
}

const bindings: Record<
  ShortcutId,
  { other: Chord; mac: Chord; browser: boolean }
> = {
  palette: {
    other: { shift: false, key: "k" },
    mac: { shift: false, key: "k" },
    browser: true,
  },
  settings: {
    other: { shift: false, key: "," },
    mac: { shift: false, key: "," },
    browser: true,
  },
  // A browser keeps Ctrl+Shift+T and ⌘T for its own tabs.
  newTerminal: {
    other: { shift: true, key: "t" },
    mac: { shift: false, key: "t" },
    browser: false,
  },
};

export const shortcutIds = Object.keys(bindings) as ShortcutId[];

/** What a key event carries; a KeyboardEvent is one. */
export interface KeyLike {
  key: string;
  code: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  isComposing?: boolean;
  keyCode?: number;
  getModifierState?(key: string): boolean;
}

/** Treat a held Enter as one press, even if the action has already finished. */
export function dropRepeatedEnter(event: KeyboardEvent) {
  if (event.key !== "Enter" || !event.repeat) return;
  event.preventDefault();
  event.stopPropagation();
}

interface PlatformFacts {
  userAgentData?: { platform?: string };
  platform?: string;
  userAgent?: string;
}

/**
 * macOS or another system. `userAgentData` first, then `navigator.platform`,
 * which WebKit on Linux reports truthfully even when its user agent names a
 * Mac, then the user agent. An iPad or iPhone keyboard uses ⌘ as a Mac does.
 */
export function detectPlatform(facts: PlatformFacts | undefined): Platform {
  const name =
    facts?.userAgentData?.platform || facts?.platform || facts?.userAgent || "";
  return /mac|iphone|ipad|ipod/i.test(name) ? "mac" : "other";
}

/**
 * The letter a key event names: its key when that is a Latin letter, so
 * Dvorak keeps its letters, else its physical key, so a Russian layout works.
 */
export function keyLetter(event: KeyLike): string | undefined {
  if (/^[a-z]$/i.test(event.key)) return event.key.toLowerCase();
  if (event.key === ",") return ",";
  const letter = /^Key([A-Z])$/.exec(event.code)?.[1];
  if (letter) return letter.toLowerCase();
  if (event.code === "Comma") return ",";
  return undefined;
}

function matches(event: KeyLike, chord: Chord, platform: Platform): boolean {
  const command =
    platform === "mac"
      ? event.metaKey && !event.ctrlKey
      : event.ctrlKey && !event.metaKey;
  return (
    command &&
    !event.altKey &&
    event.shiftKey === chord.shift &&
    keyLetter(event) === chord.key
  );
}

/** The bindings a surface takes: a browser leaves its own keys alone. */
export function boundShortcuts(surface: Surface): ShortcutId[] {
  return shortcutIds.filter(
    (id) => surface === "window" || bindings[id].browser,
  );
}

/** The binding a key event starts on this platform and surface, if any. */
export function shortcutOf(
  event: KeyLike,
  platform: Platform,
  surface: Surface,
): ShortcutId | undefined {
  if (
    event.isComposing ||
    event.keyCode === 229 ||
    // AltGr, Ctrl+Alt on Windows, types a character, never a binding.
    event.getModifierState?.("AltGraph")
  )
    return undefined;
  return boundShortcuts(surface).find((id) =>
    matches(event, bindings[id][platform], platform),
  );
}

/**
 * A modifier as a hint names it. `command` is ⌘ on macOS and Ctrl elsewhere;
 * `control` is the Control key on every system.
 */
export type Modifier = "control" | "option" | "shift" | "command";

/** Keys as a hint names them: modifiers and one key, «F6» or «K». */
export interface Keys {
  modifiers: readonly Modifier[];
  key: string;
}

/** The macOS symbols in Apple's order: ⌃⌥⇧⌘. */
const macSymbols: Record<Modifier, string> = {
  control: "⌃",
  option: "⌥",
  shift: "⇧",
  command: "⌘",
};

/** The other systems' words in their order: Ctrl, Alt, Shift. */
const otherWords: Record<Modifier, string> = {
  control: "Ctrl",
  option: "Alt",
  shift: "Shift",
  command: "Ctrl",
};

/** Apple's order on a Mac; Ctrl, Alt, Shift elsewhere, where ⌘ is Ctrl. */
const modifierOrder: Record<Platform, readonly Modifier[]> = {
  mac: ["control", "option", "shift", "command"],
  other: ["command", "control", "option", "shift"],
};

/**
 * Mac-4: every shortcut hint is written here, with the macOS symbols on a
 * Mac («⌃⇧F6», «⇧⌘T») and words elsewhere («Ctrl+Shift+F6»).
 */
export function keysLabel(keys: Keys, platform: Platform): string {
  const present = modifierOrder[platform].filter((each) =>
    keys.modifiers.includes(each),
  );
  if (platform === "mac")
    return `${present.map((each) => macSymbols[each]).join("")}${keys.key}`;
  const words = [...new Set(present.map((each) => otherWords[each]))];
  return [...words, keys.key].join("+");
}

/** The hint a row or the top bar shows: «Ctrl+Shift+T», «⌘T». */
export function shortcutLabel(id: ShortcutId, platform: Platform): string {
  const chord = bindings[id][platform];
  return keysLabel(
    {
      modifiers: chord.shift ? ["command", "shift"] : ["command"],
      key: chord.key.toUpperCase(),
    },
    platform,
  );
}

/**
 * The keys the terminal takes itself (`terminal/view.tsx`). They hold Ctrl
 * on every system, since ⌘ with a key never reaches the program.
 */
export const terminalKeys = {
  /** Moves the focus from the terminal to its toolbar. */
  leave: { modifiers: ["control", "shift"], key: "F6" },
  /** Sends Ctrl+K where Ctrl+K opens the palette (`terminalNeedsCtrlKHelp`). */
  shellCtrlK: { modifiers: ["control", "shift"], key: "K" },
  /** What `shellCtrlK` sends. */
  ctrlK: { modifiers: ["control"], key: "K" },
} as const satisfies Record<string, Keys>;

/** The binding in `aria-keyshortcuts` form: «Control+Shift+T», «Meta+T». */
export function shortcutAria(id: ShortcutId, platform: Platform): string {
  const chord = bindings[id][platform];
  return [
    platform === "mac" ? "Meta" : "Control",
    ...(chord.shift ? ["Shift"] : []),
    chord.key.toUpperCase(),
  ].join("+");
}

/** The terminal's own Ctrl+Shift+K sends Ctrl+K where Ctrl+K opens the palette. */
export function terminalNeedsCtrlKHelp(platform: Platform): boolean {
  return platform !== "mac";
}
