import { invoke } from "@tauri-apps/api/core";

/**
 * Opens an address in the browser of the device that shows ADE (platform.md 8).
 * Call it in the press itself: a browser opens a tab only then.
 */
export async function openAddress(
  value: string,
  url: URL,
  desktop: boolean,
): Promise<boolean> {
  if (!desktop) {
    window.open(url.href, "_blank", "noopener,noreferrer");
    return true;
  }
  try {
    await invoke("open_output_url", { target: value });
    return true;
  } catch {
    return false;
  }
}
