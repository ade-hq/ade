// Mac-2: Option+← and Option+→ move by word on a Mac, as in Terminal.app
// (platform.md 8). xterm.js 6.0.0 sends `CSI 1;3 D` and `CSI 1;3 C` for them
// (src/common/input/Keyboard.ts), which zsh and bash leave unbound there and
// type as `;3D` and `;3C`. `ESC b` and `ESC f` are the word moves readline,
// zle and the agent TUIs bind.
import type { KeyLike } from "../actions/keys";
import type { Platform } from "../actions/types";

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
