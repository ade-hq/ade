// Mac-4: the items of the macOS application menu that start the interface's
// own actions. The desktop sends the id `keys.ts` gives the action, so «Settings…»
// in the menu and ⌘, on the page run one function (platform.md 8).
import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { onSettled } from "solid-js";
import { shortcutIds } from "../actions/keys";
import type { ShortcutId } from "../actions/types";

/** Only an id the interface knows starts anything. */
function isShortcutId(value: string): value is ShortcutId {
  return (shortcutIds as readonly string[]).includes(value);
}

/** Calls `run` with each action chosen in the application menu. */
export function watchDesktopMenu(run: (shortcut: ShortcutId) => void) {
  if (!isTauri()) return;
  onSettled(() => {
    let channel: Channel<string> | undefined;
    // Making the channel can throw too, and that would take the page down.
    const watch = async () => {
      channel = new Channel<string>();
      channel.onmessage = (id) => {
        if (isShortcutId(id)) run(id);
      };
      await invoke("window_watch_menu", { channel });
    };
    watch().catch((error: unknown) =>
      console.error("application menu channel failed", error),
    );
    return () => {
      if (channel) channel.onmessage = () => undefined;
    };
  });
}
