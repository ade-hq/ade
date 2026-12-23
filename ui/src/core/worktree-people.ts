// ADE-486: who works in a folder now, who worked in it last, and its tasks.
//
// `Worktree.holders` is as old as the record's last Git change: the core
// publishes no worktree event when a terminal starts or ends. So the live
// terminals say who is here now, and a listing's holders add only what they
// cannot: a terminal of another space in this folder, and processes whose
// end the core could not confirm. A task's assignments name no folder and a
// reviewer may work in another one, so who worked here last is read from the
// ended terminals (`terminal.list` with `include_closed`).
import type { Common_Holder, Common_Terminal } from "../ipc/wire.generated";
import { isClosed, type Task } from "../team/team-source";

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
  /** When its last run here ended. */
  at: string;
  /** Its terminal while the tab is still there; null once it was closed. */
  terminalId: string | null;
}

const live = (terminal: Common_Terminal) =>
  terminal.state === "running" || terminal.state === "starting";

/** Null while there is no connection: nobody can say who is here now. */
export function folderNow(
  worktreeId: string,
  connected: boolean,
  terminals: readonly Common_Terminal[],
  holders: readonly Common_Holder[],
  /** Any terminal the window knows, of another space too. */
  terminal: (id: string) => Common_Terminal | undefined,
): FolderNow | null {
  if (!connected) return null;
  const here = terminals.filter(
    (item) => item.worktree_id === worktreeId && live(item),
  );
  const own = new Set(terminals.map((item) => item.id));
  return {
    terminals: [
      ...here.filter((item) => item.agent),
      ...here.filter((item) => !item.agent),
    ],
    elsewhere: holders.flatMap((holder) => {
      if (holder.kind !== "terminal" || own.has(holder.terminal_id)) return [];
      const found = terminal(holder.terminal_id);
      return found && live(found) ? [found] : [];
    }),
    unconfirmed:
      holders.some((holder) => holder.kind !== "terminal") ||
      terminals.some(
        (item) =>
          item.worktree_id === worktreeId && item.survivors === "possible",
      ),
  };
}

/**
 * The role whose run in the folder ended last, null when none is known.
 * `ended` is the listing with closed terminals, which the core keeps for 90
 * days; `terminals` are the open ones, newer than that listing.
 */
export function folderLast(
  worktreeId: string,
  terminals: readonly Common_Terminal[],
  ended: readonly Common_Terminal[],
): FolderLast | null {
  const open = new Set(terminals.map((item) => item.id));
  let last: FolderLast | null = null;
  for (const item of [
    ...terminals,
    ...ended.filter((each) => !open.has(each.id)),
  ]) {
    if (item.worktree_id !== worktreeId || live(item)) continue;
    if (!item.agent || !item.exit) continue;
    if (last && Date.parse(item.exit.at) <= Date.parse(last.at)) continue;
    last = {
      roleId: item.agent.role_id,
      at: item.exit.at,
      terminalId: open.has(item.id) ? item.id : null,
    };
  }
  return last;
}

/** The folder's tasks: open ones first, then the latest changed. */
export function folderTasks(
  worktreeId: string,
  tasks: readonly Task[],
): readonly Task[] {
  return tasks
    .filter((task) => task.worktreeId === worktreeId)
    .sort(
      (a, b) =>
        Number(isClosed(a)) - Number(isClosed(b)) ||
        a.updatedMinutes - b.updatedMinutes,
    );
}
