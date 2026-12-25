// ADE-851: a stand-in for the red run of the new cases; it asks neither the
// state nor the row.
import type { ProjectState, Worktree } from "./projects-source";

export type FolderHead =
  | { kind: "branch"; name: string }
  | { kind: "detached" | "unread" | "gone" };

export function folderHead(
  _state: ProjectState,
  _folder: Pick<Worktree, "branch" | "state"> | undefined,
): FolderHead {
  return { kind: "branch", name: "main" };
}
