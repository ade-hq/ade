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
