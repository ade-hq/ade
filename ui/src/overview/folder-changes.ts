// ADE-540: what is changed in a folder and not in Git yet (core-ipc 4.4.10).
import { byFolder, folderNow } from "../core/worktree-people";
import type { Worktree } from "../data/projects-source";
import { CoreError, type CoreClient } from "../ipc/client";
import type {
  Common_Terminal,
  Common_WorktreeChange,
  Common_worktree_changes_result,
} from "../ipc/wire.generated";
import { issueOf, type Issue } from "./task-changes";
import { allows } from "./task-changes-client";

export type FolderIssue =
  /** The connection, the right to read, or a failure without words of its own. */
  | Issue
  | "older"
  | "queueBusy"
  | "slow"
  | "tooMany"
  | "moved"
  | "gone"
  | "creating"
  | "removing"
  | "failedFolder";

export function folderAccess(
  client: CoreClient | undefined,
  project: string,
): FolderIssue | undefined {
  if (!client) return "offline";
  if (!client.welcome.features.includes("worktree_changes")) return "older";
  if (!allows(client, project, "worktree.changes")) return "denied";
}

/** Whether the commits that are not handed in can be asked for as well. */
export const readsCommits = (client: CoreClient | undefined, project: string) =>
  !!client?.welcome.features.includes("worktree_commits") &&
  allows(client, project, "worktree.commits");

const movedDuringRead = (error: unknown) =>
  error instanceof CoreError &&
  error.code === "conflict" &&
  error.payload.details.reason === "changed";

export function folderIssue(error: unknown): FolderIssue {
  if (!(error instanceof CoreError)) return issueOf(error);
  const { details } = error.payload;
  switch (error.code) {
    case "unsupported":
    case "unknown_op":
      return "older";
    case "too_many_requests":
      return "tooMany";
    case "timeout":
      return details.what === "repo_queue" ? "queueBusy" : "slow";
    case "not_found":
      return "gone";
    case "conflict":
      if (movedDuringRead(error)) return "moved";
      switch (details.state) {
        case "missing":
          return "gone";
        case "creating":
        case "removing":
          return details.state;
        case "failed":
          return "failedFolder";
      }
      return "readError";
  }
  return issueOf(error);
}

/**
 * One look at the folder. The agent may commit while the core reads; then the
 * core says so and the read is repeated once, without the person.
 */
export async function readFolder<Look>(
  request: (args: { worktree_id: string }) => Promise<Look>,
  worktree: string,
  current: () => boolean,
): Promise<Look> {
  const args = { worktree_id: worktree };
  try {
    return await request(args);
  } catch (error) {
    if (!movedDuringRead(error) || !current()) throw error;
    return request(args);
  }
}

/** A row that stands for a whole new folder. */
export const isFolder = (file: Common_WorktreeChange) =>
  file.omitted === "folder" || file.omitted === "repository";

/**
 * How many changed files have a row, when some have none; else undefined. A
 * new folder shown as one row is not a cut: its row says how many it holds.
 */
export function cutList(
  look: Pick<Common_worktree_changes_result, "files" | "total" | "truncated">,
): { shown: number; total: number | null } | undefined {
  const files = look.files.filter((file) => file.omitted !== "folder");
  const inFolders = look.files.reduce(
    (sum, file) => sum + (file.omitted === "folder" ? (file.count ?? 0) : 0),
    0,
  );
  const shown = files.length;
  if (look.total === null)
    return look.truncated ? { shown, total: null } : undefined;
  return look.total > shown + inFolders
    ? { shown, total: look.total }
    : undefined;
}

/** The folders agents work in now come first, each with their names. */
export function agentsFirst<Folder extends Pick<Worktree, "id">>(
  folders: readonly Folder[],
  terminals: readonly Common_Terminal[],
): { folder: Folder; agents: string[] }[] {
  const inFolder = byFolder(terminals);
  const rows = folders.map((folder) => ({
    folder,
    agents: (
      folderNow(true, inFolder.get(folder.id) ?? [], [], () => undefined)
        ?.terminals ?? []
    ).flatMap((terminal) => (terminal.agent ? [terminal.title] : [])),
  }));
  return [
    ...rows.filter((row) => row.agents.length),
    ...rows.filter((row) => !row.agents.length),
  ];
}
