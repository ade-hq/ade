// The system folder dialog of the desktop window (accounts.md 2.2). The
// window's capability grants the dialog's open command and nothing else of the
// plugin. The phone and a plain browser have none, and type the path.
import { invoke } from "@tauri-apps/api/core";
import { desktopWindow } from "../desktop";
import { isMacOS } from "../terminal/word-keys";

export function canPickFolder(): boolean {
  return desktopWindow() !== null;
}

/** The chosen folder, or null when the owner closed the dialog. */
export async function pickFolder(title: string): Promise<string | null> {
  const chosen: unknown = await invoke("plugin:dialog|open", {
    options: { directory: true, multiple: false, title },
  });
  return typeof chosen === "string" && chosen !== "" ? chosen : null;
}

export async function pickProgram(title: string): Promise<string | null> {
  const extensions = isMacOS(navigator)
    ? ["app"]
    : /Windows/i.test(navigator.userAgent)
      ? ["exe"]
      : undefined;
  const chosen: unknown = await invoke("plugin:dialog|open", {
    options: {
      directory: false,
      multiple: false,
      title,
      filters: extensions && [{ name: title, extensions }],
    },
  });
  return typeof chosen === "string" && chosen !== "" ? chosen : null;
}

export async function pickJsonFile(title: string): Promise<string | null> {
  const chosen: unknown = await invoke("plugin:dialog|open", {
    options: {
      multiple: false,
      directory: false,
      title,
      filters: [{ name: "JSON", extensions: ["json"] }],
    },
  });
  return typeof chosen === "string" && chosen !== "" ? chosen : null;
}
export async function pickOwnerPagesFile(
  title: string,
): Promise<string | null> {
  const chosen: unknown = await invoke("plugin:dialog|open", {
    options: {
      multiple: false,
      directory: false,
      title,
      filters: [{ name: "JSON Lines", extensions: ["jsonl"] }],
    },
  });
  return typeof chosen === "string" && chosen !== "" ? chosen : null;
}
