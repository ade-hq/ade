// A path as the owner reads it: their home written as ~ (display only; the
// whole path stays the tooltip and what a screen reader reads).
import type { Common_AccountClientInfo } from "../ipc/wire.generated";

const separatorOf = (path: string) =>
  path.includes("\\") && !path.includes("/") ? "\\" : "/";

/**
 * The home of the user the core runs as. Claude Code, Codex and Qwen Code
 * keep their default home as a dot folder right in it (`~/.claude`,
 * `~/.codex`, `~/.qwen`; accounts.md 1.2), so it is the folder above.
 */
export function userHome(
  clients: readonly Common_AccountClientInfo[] | undefined,
): string | null {
  for (const info of clients ?? []) {
    const path = info.default_home;
    const cut = path.lastIndexOf(separatorOf(path));
    if (cut > 0 && path.slice(cut + 1).startsWith("."))
      return path.slice(0, cut);
  }
  return null;
}

/** The path with the home as ~, or as it is when it lies outside the home. */
export function homeShort(path: string, home: string | null): string {
  if (!home) return path;
  if (path === home) return "~";
  return path.startsWith(home + separatorOf(home))
    ? `~${path.slice(home.length)}`
    : path;
}

/** The path cut after each separator, where a line may break. */
export function pathPieces(path: string): string[] {
  return path.split(/(?<=[/\\])/);
}
