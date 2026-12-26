// The agents of a project as a tree (ADE-933): the roles a person works with
// stand at the top, and whoever one of them started stands under it. One level,
// since only a PM and a lead may start a role (control.md 4.3).
import type {
  Common_AdapterRole,
  Common_ControlRole,
  Common_ControlSet,
  Common_Terminal,
} from "../ipc/wire.generated";

export interface TreeRow {
  /** The tab's id, or the role's own while it waits for its first start. */
  key: string;
  roleId: string;
  /** The role's own name in the project, as `pm` or `dev-2`. */
  roleKey?: string;
  /** When the role was made; the order never follows its state. */
  at?: string;
  control?: Common_ControlRole;
  terminal?: Common_Terminal;
  /** A role that waits for its first start. */
  waiting?: Common_AdapterRole;
  /** It went while its branch stood open, and keeps its place there. */
  gone?: true;
}

export interface RosterTree {
  top: readonly TreeRow[];
  /** By the role they stand under; a role nobody stands under has no entry. */
  under: ReadonlyMap<string, readonly TreeRow[]>;
}

const heads: ReadonlySet<Common_ControlSet> = new Set([
  "pm",
  "lead",
  "duty",
  "agent",
]);

/** A lead: its row has room for the agents it starts, before the first of them. */
export const startsAgents = (row: TreeRow) => row.control?.set === "lead";

function byAge(a: TreeRow, b: TreeRow): number {
  if (a.at === undefined || b.at === undefined)
    return Number(a.at === undefined) - Number(b.at === undefined);
  return (
    Date.parse(a.at) - Date.parse(b.at) ||
    (a.roleId < b.roleId ? -1 : Number(a.roleId > b.roleId))
  );
}

export function treeRows(
  terminals: readonly Common_Terminal[],
  waiting: readonly Common_AdapterRole[],
  roles: readonly Common_AdapterRole[],
  /**
   * The core sends every change of the roles. It names a new tab before its role
   * and takes a role away before its tab, so a tab without one is in between and
   * is not drawn: it would stand at the top for that moment.
   */
  live = false,
): TreeRow[] {
  const known = new Map(roles.map((role) => [role.id, role]));
  const placed = live
    ? terminals.filter(({ agent }) => agent && known.has(agent.role_id))
    : terminals;
  return [
    ...placed.map((terminal) => {
      const roleId = terminal.agent?.role_id ?? "";
      const role = known.get(roleId);
      return {
        key: terminal.id,
        roleId,
        roleKey: role?.key,
        at: role?.created_at,
        control: role?.control,
        terminal,
      };
    }),
    ...waiting.map((role) => ({
      key: role.id,
      roleId: role.id,
      roleKey: role.key,
      at: role.created_at,
      control: role.control,
      waiting: role,
    })),
  ].sort(byAge);
}

/** The PM first, then the leads, then whoever else stands at the top. */
const place = ({ control }: TreeRow) =>
  control?.set === "pm" ? 0 : control?.set === "lead" ? 1 : 2;

export function rosterTree(rows: readonly TreeRow[]): RosterTree {
  const byRole = new Map(rows.map((row) => [row.roleId, row]));
  // Whoever started a role may be gone: its agents pass to the oldest lead,
  // else to the PM (control.md 4.2, scope T).
  const heir = (["lead", "pm"] as const)
    .map((set) => rows.find((row) => row.control?.set === set))
    .find((row) => row !== undefined);
  const starter = (row: TreeRow): TreeRow | undefined => {
    const { control } = row;
    if (!control || heads.has(control.set)) return undefined;
    // The person started it, here or from a command line.
    if (control.started_by.kind !== "role") return undefined;
    const found = byRole.get(control.started_by.role_id) ?? heir;
    return found === row ? undefined : found;
  };
  const top: TreeRow[] = [];
  const under = new Map<string, TreeRow[]>();
  for (const row of rows) {
    let head = starter(row);
    // One level: under the role at the top, whatever stands between.
    for (let step = 0; head && step < rows.length; step += 1) {
      const next = starter(head);
      if (!next) break;
      head = next;
    }
    if (!head || head === row || starter(head)) {
      top.push(row);
      continue;
    }
    const branch = under.get(head.roleId);
    if (branch) branch.push(row);
    else under.set(head.roleId, [row]);
  }
  // The sort is stable: by age among the same.
  return { top: top.sort((a, b) => place(a) - place(b)), under };
}

/**
 * The rows of each branch that is open or was opened on this visit. One whose
 * agent went meanwhile stays, marked, until the page is left (`last` is then
 * undefined), so the rows below it keep their place.
 */
export function openBranches(
  tree: RosterTree,
  open: (roleId: string) => boolean,
  last: ReadonlyMap<string, readonly TreeRow[]> | undefined,
): ReadonlyMap<string, readonly TreeRow[]> {
  const here = new Set(
    [tree.top, ...tree.under.values()].flat().map((row) => row.roleId),
  );
  const branches = new Map<string, readonly TreeRow[]>();
  for (const { roleId } of tree.top) {
    if (!open(roleId) && !last?.has(roleId)) continue;
    const gone = (last?.get(roleId) ?? [])
      .filter((row) => !here.has(row.roleId))
      .map((row) => ({ ...row, gone: true as const }));
    const rows = [...(tree.under.get(roleId) ?? []), ...gone];
    branches.set(roleId, rows.sort(byAge));
  }
  return branches;
}

/**
 * What a folded branch leaves in sight: whoever needs the person, at every
 * width. Nothing folds away by itself, so a row stays once it is answered,
 * until its branch is opened or the page is left (`last` is then undefined).
 */
export function inSight(
  tree: RosterTree,
  open: (roleId: string) => boolean,
  needsPerson: (row: TreeRow) => boolean,
  last: ReadonlyMap<string, readonly TreeRow[]> | undefined,
): ReadonlyMap<string, readonly TreeRow[]> {
  const found = new Map<string, readonly TreeRow[]>();
  for (const { roleId } of tree.top) {
    if (open(roleId)) continue;
    const before = new Set(last?.get(roleId)?.map((row) => row.roleId));
    const rows = (tree.under.get(roleId) ?? []).filter(
      (row) => before.has(row.roleId) || needsPerson(row),
    );
    if (rows.length > 0) found.set(roleId, rows);
  }
  return found;
}

export interface BranchNumbers {
  total: number;
  working: number;
  free: number;
  stopped: number;
  attention: number;
}

/** What the starter's row says of its agents: each is in one number only. */
export function branchNumbers(
  rows: readonly TreeRow[],
  needsPerson: (row: TreeRow) => boolean,
): BranchNumbers {
  const numbers = { working: 0, free: 0, stopped: 0, attention: 0 };
  const place = (row: TreeRow): keyof typeof numbers => {
    const { terminal } = row;
    if (needsPerson(row)) return "attention";
    if (
      !terminal ||
      terminal.state === "exited" ||
      terminal.state === "lost" ||
      terminal.agent?.state === "ended"
    )
      return "stopped";
    return terminal.agent?.state === "waiting_input" && !terminal.background
      ? "free"
      : "working";
  };
  for (const row of rows) numbers[place(row)] += 1;
  return { total: rows.length, ...numbers };
}

// Which branches the person opened, per project and on this device.
const foldVersion = 1;
export const foldKey = (projectId: string) =>
  `ade.ui.agents.v${String(foldVersion)}:${projectId}`;
const memory = new Map<string, readonly string[]>();

export function readOpenBranches(projectId: string): readonly string[] {
  try {
    const saved: unknown = JSON.parse(
      localStorage.getItem(foldKey(projectId)) ?? "[]",
    );
    return Array.isArray(saved)
      ? saved.filter((id): id is string => typeof id === "string")
      : [];
  } catch {
    return memory.get(projectId) ?? [];
  }
}

export function writeOpenBranches(projectId: string, open: readonly string[]) {
  memory.set(projectId, open);
  try {
    if (open.length > 0)
      localStorage.setItem(foldKey(projectId), JSON.stringify(open));
    else localStorage.removeItem(foldKey(projectId));
  } catch {
    // Storage is off or full: `memory` keeps the choice for this page.
  }
}
