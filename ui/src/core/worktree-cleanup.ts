// ADE-545: which task folders may go and why the others stay, as the core
// judges them (core-ipc.md 4.4.9), and the words for it.
import type { CoreClient } from "../ipc/client";
import type {
  Worktrees_CleanupFolder,
  Worktrees_CleanupLogEntry,
  Worktrees_CleanupMode,
  Worktrees_FolderDetails,
  Worktrees_FolderReason,
} from "../ipc/wire.generated";
import { strings } from "../strings";

export const CLEANUP_FEATURE = "worktree_cleanup";

const text = strings.core.worktrees.cleanup;

/** `worktree_ids` takes this many. */
const FOLDERS_ASKED = 20;
/** File names in a reason before it counts the rest. */
const FILES_NAMED = 5;
const DAY = 86_400_000;

/** A folder of the plan, or what a refused removal said of it instead. */
export type CleanupFolder = Omit<Worktrees_CleanupFolder, "reason"> & {
  reason: Worktrees_FolderReason | "changed_since_plan" | null;
};

export interface CleanupPlan {
  mode: Worktrees_CleanupMode;
  days: number;
  folders: ReadonlyMap<string, CleanupFolder>;
  /** When the core last looked at the folders by itself. */
  lastCheck: string | null;
}

/** Nothing keeps it, only the automatic pass leaves it, or it stays. */
export type CleanupGroup = "ready" | "byHand" | "stays";

export function groupOf(folder: Pick<CleanupFolder, "holds">): CleanupGroup {
  if (folder.holds === null) return "ready";
  return folder.holds === "automatic" ? "byHand" : "stays";
}

/** The person's own tick, which stands while the folder's reason does. */
export interface Choice {
  reason: CleanupFolder["reason"];
  ticked: boolean;
}

/** A folder that must stay is never ticked, whatever was chosen before. */
export function isTicked(
  folder: Pick<CleanupFolder, "holds" | "reason">,
  choice: Choice | undefined,
  /** The last removal left it, so only the person ticks it again. */
  refused: boolean,
): boolean {
  if (folder.holds === "all") return false;
  if (choice && choice.reason === folder.reason) return choice.ticked;
  return folder.reason === null && !refused;
}

/** What the question to remove showed of a folder; a change of it is not agreed to. */
export const shownAs = ({
  branch,
  head,
  reason,
}: Pick<CleanupFolder, "branch" | "head" | "reason">) =>
  JSON.stringify([branch, head, reason]);

/** The plan of these folders, or of all of them, page after page. */
export async function readPlan(
  client: Pick<CoreClient, "request">,
  projectId: string,
  ids: readonly string[] | null,
  /** How many folders the core has judged so far. */
  judged: (count: number) => void = () => undefined,
): Promise<CleanupPlan> {
  const folders = new Map<string, CleanupFolder>();
  let answer: Omit<CleanupPlan, "folders"> = {
    mode: "suggest",
    days: 0,
    lastCheck: null,
  };
  const parts: (string[] | undefined)[] = ids ? [] : [undefined];
  for (let at = 0; ids && at < ids.length; at += FOLDERS_ASKED)
    parts.push(ids.slice(at, at + FOLDERS_ASKED));
  for (const part of parts) {
    let after: string | null = null;
    do {
      const page: {
        mode: Worktrees_CleanupMode;
        days: number;
        folders: Worktrees_CleanupFolder[];
        next: string | null;
        last_pass: { at: string } | null;
      } = await client.request("worktree.cleanup.plan", {
        project_id: projectId,
        ...(part ? { worktree_ids: part } : {}),
        ...(after ? { after } : {}),
      });
      answer = {
        mode: page.mode,
        days: page.days,
        lastCheck: page.last_pass?.at ?? null,
      };
      for (const folder of page.folders)
        if (folder.reason !== "main_folder")
          folders.set(folder.worktree_id, folder);
      judged(folders.size);
      after = page.next;
    } while (after);
  }
  return { ...answer, folders };
}

/** What a refused removal says of the folder, in place of the plan's answer. */
export function refusedFolder(
  folder: CleanupFolder,
  details: Record<string, unknown>,
): CleanupFolder | null {
  if (typeof details.reason !== "string" || !(details.reason in text.reasons))
    return null;
  return {
    ...folder,
    reason: details.reason as CleanupFolder["reason"],
    holds: "all",
    details: details as Worktrees_FolderDetails,
  };
}

/** The names behind the ids; undefined for one the window does not know. */
export interface CleanupNames {
  terminal(id: string): string | undefined;
  /** The one agent of a folder. */
  agent(worktreeId: string): string | undefined;
  /** A task's key. */
  task(id: string): string | undefined;
}

const known = (
  ids: readonly string[] | undefined,
  name: (id: string) => string | undefined,
) => (ids ?? []).flatMap((id) => name(id) ?? []);

/** An error's words inside a sentence that goes on after them. */
const errorWords = (code: string | undefined) =>
  (code === undefined
    ? strings.core.unexpected
    : (strings.core.errors[code] ?? strings.core.unknownError(code))
  ).replace(/\.$/, "");

/**
 * The files that keep a folder, by their top names. When the names are cut,
 * the number of all files is there, so nobody agrees to one unseen.
 */
export function ignoredNames(details: Worktrees_FolderDetails): string {
  const groups = details.groups ?? [];
  const named = groups.slice(0, FILES_NAMED);
  const listed = groups.reduce((sum, group) => sum + group.files, 0);
  const all = details.count ?? listed;
  const names = named
    .map(({ path, files }) => (files > 1 ? `${path} (${String(files)})` : path))
    .join(", ");
  // The core names a hundred at most: then how many more is not known.
  const whole = all <= listed;
  if (whole && named.length === groups.length) return names;
  return text.files(names, whole ? groups.length - named.length : 0, all);
}

/** Where the core does not name the close: the waiting time ends `days` after it. */
export const closedAt = (until: string, days: number) =>
  new Date(Date.parse(until) - days * DAY).toISOString();

/** The files that the core found unsaved when it judged the folder. */
export const notInGit = ({ details }: CleanupFolder) =>
  (details.modified ?? 0) + (details.untracked ?? 0);

function reasonLine(
  folder: CleanupFolder,
  plan: Pick<CleanupPlan, "mode" | "days">,
  names: CleanupNames,
): string {
  const { details } = folder;
  const say = text.reasons;
  switch (folder.reason) {
    case null:
    case "main_folder":
      return "";
    case "in_use":
      return say.in_use(known(details.terminal_ids, names.terminal));
    case "outside_program":
      return say.outside_program(details.programs ?? []);
    case "will_resume":
      return say.will_resume(names.agent(folder.worktree_id));
    case "task_open":
      return say.task_open(known(details.task_ids, names.task));
    case "locked":
      return say.locked(details.lock_reason || null);
    case "uncommitted":
      return say.uncommitted(notInGit(folder));
    case "not_in_main":
    case "pushed_only":
      return say[folder.reason](details.merge_recorded === true);
    case "ignored_files":
      return say.ignored_files(ignoredNames(details));
    case "removal_failed":
      return say.removal_failed(errorWords(details.code));
    case "waiting":
      if (!details.until) return "";
      return plan.mode === "automatic"
        ? say.waiting(details.until)
        : text.closed(details.closed_at ?? closedAt(details.until, plan.days));
    case "not_checked":
      return say.not_checked(folder.holds === "automatic");
    default:
      return say[folder.reason]();
  }
}

/** What a person does before the removal; null when the page knows of nothing. */
export function firstLine(
  { reason, details, partly_removed }: CleanupFolder,
  names: CleanupNames,
): string | null {
  const { first } = strings.core.worktrees;
  // One that was cut off says what to do in its own words.
  if (partly_removed) return null;
  switch (reason) {
    case "in_use":
      return first.terminals(known(details.terminal_ids, names.terminal));
    case "uncommitted":
      return first.files;
    default:
      return null;
  }
}

/** Why the folder stays and what to do, one sentence group in a line. */
export function reasonLines(
  folder: CleanupFolder,
  plan: Pick<CleanupPlan, "mode" | "days">,
  names: CleanupNames,
): string[] {
  if (folder.partly_removed && folder.reason === "uncommitted")
    return [text.cutOffNew(notInGit(folder))];
  return [
    folder.partly_removed ? text.cutOff : "",
    reasonLine(folder, plan, names),
  ].filter(Boolean);
}

/** The space that these removals freed; null when one of them has no size. */
export function freedBy(
  entries: readonly Pick<Worktrees_CleanupLogEntry, "op_id" | "freed_bytes">[],
  operations: readonly string[],
): number | null {
  const sizes = new Map(entries.map((item) => [item.op_id, item.freed_bytes]));
  let sum = 0;
  for (const id of operations) {
    const size = sizes.get(id);
    if (size === undefined || size === null) return null;
    sum += size;
  }
  return sum;
}

/** Who removed a folder, in the history. */
export function removedBy(by: Worktrees_CleanupLogEntry["by"]): string {
  return by.kind === "role" ? (by.key ?? text.by.role) : text.by[by.kind];
}

/** What a removal left undone, for its row in the history. */
export function outcomeLine(entry: Worktrees_CleanupLogEntry): string | null {
  if (entry.outcome === "leftover")
    return text.leftover(entry.leftover_path ?? entry.path);
  return entry.outcome === "failed"
    ? text.failed(errorWords(entry.code))
    : null;
}
