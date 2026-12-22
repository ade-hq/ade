// Mac-2: Option+← and Option+→ move by word on a Mac, as in Terminal.app
// (platform.md 8). xterm.js 6.0.0 sends `CSI 1;3 D` and `CSI 1;3 C` for them
// (src/common/input/Keyboard.ts), which zsh and bash leave unbound there and
// type as `;3D` and `;3C`. `ESC b` and `ESC f` are the word moves readline,
// zle and the agent TUIs bind.
import { detectPlatform, type KeyLike } from "../actions/keys";
import type { Platform } from "../actions/types";

/** What a browser says of its device; a Navigator is one. */
type DeviceFacts = NonNullable<Parameters<typeof detectPlatform>[0]> & {
  maxTouchPoints?: number;
};

/**
 * Mac-2: macOS itself, where «Option как Meta в терминале» is offered
 * (platform.md 8). The key bindings treat an iPhone and an iPad as a Mac, for
 * ⌘; this does not. iPadOS in desktop mode reports `MacIntel` and a Mac user
 * agent, and only its touch screen tells it apart: a Mac has none.
 */
export function isMacOS(facts: DeviceFacts | undefined): boolean {
  if (detectPlatform(facts) !== "mac") return false;
  const named = `${facts?.userAgentData?.platform ?? ""} ${facts?.platform ?? ""} ${facts?.userAgent ?? ""}`;
  if (/iphone|ipad|ipod/i.test(named)) return false;
  return (facts?.maxTouchPoints ?? 0) <= 1;
}

/** What Option with an arrow sends to a Mac's terminal, if it moves by word. */
export function wordMove(
  event: KeyLike,
  platform: Platform,
): string | undefined {
  if (
    platform !== "mac" ||
    !event.altKey ||
    event.ctrlKey ||
    event.metaKey ||
    event.shiftKey
  )
    return undefined;
  if (event.key === "ArrowLeft") return "\x1bb";
  if (event.key === "ArrowRight") return "\x1bf";
  return undefined;
}
