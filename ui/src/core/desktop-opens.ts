import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { createEffect, onSettled } from "solid-js";

/** Calls `open` with the address of each desktop notice pressed for this window. */
export function watchDesktopOpens(open: (address: string) => void) {
  if (!isTauri()) return;
  onSettled(() => {
    let channel: Channel<string> | undefined;
    // Making the channel can throw too, and that would take the page down.
    const watch = async () => {
      channel = new Channel<string>();
      channel.onmessage = open;
      await invoke("window_watch_opens", { channel });
    };
    watch().catch((error: unknown) =>
      console.error("window notice channel failed", error),
    );
    return () => {
      if (channel) channel.onmessage = () => undefined;
    };
  });
}

/**
 * Puts `count` on the Dock icon of the window, and no badge at 0. The window
 * sets it on macOS only (platform.md 17.1).
 */
export function showDockBadge(count: () => number) {
  if (!isTauri()) return;
  createEffect(count, (value) => {
    void invoke("window_badge", { count: value }).catch(() => undefined);
  });
}

const typedIn =
  'textarea:not([readonly]), input:not([type]), input[type="text"]';

let waiting: MutationObserver | undefined;

/**
 * Runs `go` once no dialog hides the page. A dialog with text in it stays
 * open until the owner closes it, and only the last `go` waits for that.
 */
export function clearPage(go: () => void) {
  waiting?.disconnect();
  waiting = undefined;
  // The palette closes with its few words: its command would lose to the row.
  const written = [
    ...document.querySelectorAll<HTMLDialogElement>(
      "dialog[open]:not(.command-palette)",
    ),
  ].find((dialog) =>
    [
      ...dialog.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>(
        typedIn,
      ),
    ].some((field) => field.value.trim()),
  );
  if (written) {
    // Some dialogs leave the page without a `close` event.
    waiting = new MutationObserver(() => {
      if (!written.open || !written.isConnected) clearPage(go);
    });
    waiting.observe(document.body, {
      attributeFilter: ["open"],
      childList: true,
      subtree: true,
    });
    return;
  }
  document
    .querySelectorAll<HTMLDialogElement>(
      ".command-palette[open], .found-mail[open], .drawer[open], .project-page dialog[open]",
    )
    .forEach((dialog) => dialog.close());
  go();
}
