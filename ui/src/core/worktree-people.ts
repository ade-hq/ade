// ADE-486: who is in a folder now, who worked in it last, and its tasks.
//
// `Worktree.holders` is as old as the record's last Git change: the core
// publishes no worktree event when a terminal starts or ends. So the live
// terminals say who is here now, and a listing's holders add only what they
// cannot: a terminal of another space in this folder, and processes whose
// end the core could not confirm. A task's assignments name no folder and a
// reviewer may work in another one, so who worked here last is read from the
// ended terminals (`terminal.list` with `include_closed`).
//
// A terminal whose folder was deleted has no `worktree_id` any more, so it
// counts for no folder.
import type { Worktree } from "../data/projects-source";
import type { Common_Holder, Common_Terminal } from "../ipc/wire.generated";
import { holds, isClosed, type Task } from "../team/team-source";
import type { RoleTask } from "./CoreRoster";

export interface FolderNow {
  /** The project's terminals open in the folder, agents first. */
  terminals: readonly Common_Terminal[];
  /** Terminals of another space in it; this page has no way to them. */
  elsewhere: readonly Common_Terminal[];
  /** Something started here may still run: its end was not confirmed. */
  unconfirmed: boolean;
}

export interface FolderLast {
  roleId: string;
  title: string;
  /** When its last run here ended. */
  at: string;
  /** Its terminal while the tab is still there; null once it was closed. */
  terminalId: string | null;
}

const live = (terminal: Common_Terminal) =>
  terminal.state === "running" || terminal.state === "starting";

/** A stopped agent is not in the folder, even with its tab still open. */
const here = (terminal: Common_Terminal) =>
  live(terminal) && terminal.agent?.state !== "ended";

/** Terminals by the folder they run or ran in. */
export function byFolder(
  terminals: readonly Common_Terminal[],
): ReadonlyMap<string, readonly Common_Terminal[]> {
  const folders = new Map<string, Common_Terminal[]>();
  for (const terminal of terminals) {
    if (!terminal.worktree_id) continue;
    const found = folders.get(terminal.worktree_id);
    if (found) found.push(terminal);
    else folders.set(terminal.worktree_id, [terminal]);
  }
  return folders;
}

/** Null while there is no connection: nobody can say who is here now. */
export function folderNow(
  connected: boolean,
  /** The project's own terminals in the folder. */
  terminals: readonly Common_Terminal[],
  holders: readonly Common_Holder[],
  /** A terminal of another space the window knows. */
  other: (id: string) => Common_Terminal | undefined,
): FolderNow | null {
  if (!connected) return null;
  const present = terminals.filter(here);
  return {
    terminals: [
      ...present.filter((item) => item.agent),
      ...present.filter((item) => !item.agent),
    ],
    elsewhere: holders.flatMap((holder) => {
      const found =
        holder.kind === "terminal" ? other(holder.terminal_id) : undefined;
      return found && here(found) ? [found] : [];
    }),
    unconfirmed:
      holders.some((holder) => holder.kind !== "terminal") ||
      terminals.some((item) => item.survivors === "possible"),
  };
}

function endedAt(terminal: Common_Terminal): string | undefined {
  if (terminal.exit) return terminal.exit.at;
  return terminal.agent?.state === "ended"
    ? terminal.agent.state_since
    : undefined;
}

/**
 * The role whose run in the folder ended last, null when none is known.
 * `closed` are the terminals without a tab, which the core keeps for 90 days.
 */
export function folderLast(
  terminals: readonly Common_Terminal[],
  closed: readonly Common_Terminal[],
): FolderLast | null {
  let last: FolderLast | null = null;
  const take = (item: Common_Terminal, open: boolean) => {
    const at = endedAt(item);
    if (!item.agent || !at || here(item)) return;
    if (last && Date.parse(at) <= Date.parse(last.at)) return;
    last = {
      roleId: item.agent.role_id,
      title: item.title,
      at,
      terminalId: open ? item.id : null,
    };
  };
  for (const item of terminals) take(item, true);
  for (const item of closed) take(item, false);
  return last;
}

/** Each folder's tasks: open ones first, then the latest changed. */
export function folderTasks(
  tasks: readonly Task[],
): ReadonlyMap<string, readonly Task[]> {
  const folders = new Map<string, Task[]>();
  for (const task of tasks) {
    if (!task.worktreeId) continue;
    const found = folders.get(task.worktreeId);
    if (found) found.push(task);
    else folders.set(task.worktreeId, [task]);
  }
  for (const found of folders.values())
    found.sort(
      (a, b) =>
        Number(isClosed(a)) - Number(isClosed(b)) ||
        a.updatedMinutes - b.updatedMinutes,
    );
  return folders;
}

/**
 * The folder of a task: it, "deleted" or "none"; null while it is not known.
 * Deleting a folder clears the task's link to it and leaves the branch, which
 * the core only ever writes together with a folder. So a link to a folder
 * that is not listed is no proof: a new folder's task can come before it.
 */
export function taskFolder(
  task: Pick<Task, "worktreeId" | "branch">,
  worktrees: readonly Worktree[] | null,
): Worktree | "deleted" | "none" | null {
  if (!task.worktreeId) return task.branch ? "deleted" : "none";
  return worktrees?.find((item) => item.id === task.worktreeId) ?? null;
}

const inside = (path: string, folder: string) =>
  path === folder || ["/", "\\"].some((sep) => path.startsWith(folder + sep));

/**
 * ADE-539: the folder an agent works in, "deleted" when it is gone, null while
 * the project's folders are not known. An agent starts only in the project's
 * own folder or in a listed one, and the core announces a folder before a
 * terminal in it; so here, unlike with a task, a link to a folder that is not
 * listed is a deleted one. The core clears that link later.
 */
export function agentFolder(
  terminal: Pick<Common_Terminal, "worktree_id" | "cwd">,
  worktrees: readonly Worktree[] | null,
): Worktree | "deleted" | null {
  const main = worktrees?.find((item) => item.location === "main");
  if (!main) return null;
  const { worktree_id, cwd } = terminal;
  if (!worktree_id) return inside(cwd, main.path) ? main : "deleted";
  return worktrees?.find((item) => item.id === worktree_id) ?? "deleted";
}

/**
 * The task an agent's folder is for: the one of the folder's that the agent
 * holds, else the folder's first. In a folder without a task it is what the
 * agent holds elsewhere, as a lead does in the project's own folder; `held` is
 * only the first of those, so it does not say what the agent holds here.
 */
export function agentTask(
  tasks: readonly Task[],
  folder: Worktree | "deleted",
  roleId: string,
  held: RoleTask | null,
): Pick<RoleTask, "key" | "title" | "more"> | null {
  const found =
    folder === "deleted" ? [] : (folderTasks(tasks).get(folder.id) ?? []);
  const task = found.find((item) => holds(roleId, item)) ?? found[0];
  return task
    ? { key: task.id, title: task.title, more: found.length - 1 }
    : held;
}
