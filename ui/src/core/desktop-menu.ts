// Mac-4: the items of the macOS application menu that start the interface's
// own actions. The desktop sends the id `keys.ts` gives the action, so «Settings…»
// in the menu and ⌘, on the page run one function (platform.md 8).
// ADE-618: the page tells the menu its words in the window's language, and
// whether «New Terminal» can run now.
import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { createEffect, createMemo, onSettled } from "solid-js";
import { watchDialogKeys } from "../actions/dialog-keys";
import { shortcutIds } from "../actions/keys";
import type { Platform, ShortcutId } from "../actions/types";
import en from "../i18n/menu-bar/en.json";
import ru from "../i18n/menu-bar/ru.json";
import { language, type Language } from "../strings";

/**
 * The menu bar's texts. The desktop holds the English ones too, for a start
 * before any page has spoken (app/src-tauri/src/app_menu.rs).
 */
export const menuWords: Record<Language, typeof en> = { en, ru };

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

function tell(command: string, args: Record<string, unknown>): void {
  invoke(command, args).catch((error: unknown) =>
    console.error("application menu not told", error),
  );
}

/**
 * Tells the menu bar its words, and whether «New Terminal» can run: when
 * `canOpen` says so and no dialog keeps the keys. Only macOS has the menu.
 */
export function tellDesktopMenu(platform: Platform, canOpen: () => boolean) {
  if (!isTauri() || platform !== "mac") return;
  createEffect(language, (value) =>
    tell("window_menu_words", { words: menuWords[value] }),
  );
  const kept = watchDialogKeys();
  const ready = createMemo(() => canOpen() && !kept());
  createEffect(ready, (value) =>
    tell("window_menu_new_terminal", { ready: value }),
  );
}
