// ADE-851: what a project's main folder is on, as the header and the projects
// list name it. The repository's default branch is not asked here.
import type { ProjectState, Worktree } from "./projects-source";

export type FolderHead =
  { kind: "branch"; name: string } | { kind: "detached" | "unread" | "gone" };

/** The main folder's row; undefined while the registry has not given it. */
export function folderHead(
  state: ProjectState,
  folder: Pick<Worktree, "branch" | "state"> | undefined,
): FolderHead {
  if (state === "missing" || folder?.state === "missing")
    return { kind: "gone" };
  // A folder with another problem keeps the row of the repository it was.
  if (state !== "ok" || !folder) return { kind: "unread" };
  return folder.branch
    ? { kind: "branch", name: folder.branch }
    : { kind: "detached" };
}
