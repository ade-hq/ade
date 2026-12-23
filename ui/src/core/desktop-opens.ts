import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { onSettled } from "solid-js";

/** Calls `open` with the address of each desktop notice pressed for this window. */
export function watchDesktopOpens(open: (address: string) => void) {
  if (!isTauri()) return;
  onSettled(() => {
    const channel = new Channel<string>();
    channel.onmessage = open;
    void invoke("window_watch_opens", { channel }).catch(() => undefined);
    return () => {
      channel.onmessage = () => undefined;
    };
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
