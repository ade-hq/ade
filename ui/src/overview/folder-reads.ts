// One folder, two reads: what is not in Git yet, then the commits that are
// not handed in (core-ipc 4.4.11, "On one screen with 4.4.10"). Sent together,
// the second would wait in the core behind the first and could run out of time.
import { createSignal } from "solid-js";
import { folderIssue, type FolderIssue } from "./folder-changes";

export type Outcome<Look> = { look: Look } | { issue: FolderIssue };

const forBoth: ReadonlySet<FolderIssue> = new Set<FolderIssue>([
  "offline",
  "denied",
  "older",
  "gone",
  "creating",
  "removing",
  "failedFolder",
]);

/** The connection, the right or the folder itself: the other read has the same reason. */
export const holdsForBoth = (issue: FolderIssue) => forBoth.has(issue);

async function outcomeOf<Look>(
  ask: () => Promise<Look>,
): Promise<Outcome<Look>> {
  try {
    return { look: await ask() };
  } catch (error) {
    return { issue: folderIssue(error) };
  }
}

type AtCommit = { head: string | null };

/**
 * Reads what is not in Git and then the commits, or the commits alone. When
 * the commits show that the agent committed after the first read, that one is
 * the older and is repeated once.
 */
export async function readInOrder<
  Changes extends AtCommit,
  Commits extends AtCommit,
>(
  start: "changes" | "commits",
  ask: {
    changes: () => Promise<Changes>;
    /** Absent when the core or the right does not allow it. */
    commits?: () => Promise<Commits>;
  },
  show: {
    changes: (outcome: Outcome<Changes>) => void;
    commits: (outcome: Outcome<Commits>) => void;
  },
  current: () => boolean,
  /** The last commit of the changes that are on the screen already. */
  shownHead?: string | null,
): Promise<void> {
  let head = shownHead;
  async function changes() {
    const outcome = await outcomeOf(ask.changes);
    if (!current()) return false;
    head = "look" in outcome ? outcome.look.head : undefined;
    show.changes(outcome);
    return "look" in outcome || !holdsForBoth(outcome.issue);
  }
  if (start === "changes" && !(await changes())) return;
  if (!ask.commits) return;
  const commits = await outcomeOf(ask.commits);
  if (!current()) return;
  show.commits(commits);
  const outdated =
    "look" in commits
      ? head !== undefined && head !== commits.look.head
      : holdsForBoth(commits.issue);
  if (outdated) await changes();
}

/** What one group shows. An older answer stays while the same folder is read again. */
export function createGroup<Look extends { worktree_id: string }>(
  worktree: () => string,
) {
  const [loading, setLoading] = createSignal(false);
  const [issue, setIssue] = createSignal<FolderIssue>();
  const [seen, setSeen] = createSignal<Look>();
  return {
    loading,
    issue,
    /** Never an answer about another folder than the one named above it. */
    look() {
      const last = seen();
      return last?.worktree_id === worktree() ? last : undefined;
    },
    start() {
      setIssue(undefined);
      setLoading(true);
    },
    stop() {
      setLoading(false);
    },
    show(outcome: Outcome<Look>) {
      setLoading(false);
      setIssue("issue" in outcome ? outcome.issue : undefined);
      setSeen(() => ("look" in outcome ? outcome.look : undefined));
    },
    /** Another folder, another connection, or the tab was left. */
    reset(id: string) {
      setLoading(false);
      setIssue(undefined);
      setSeen((last) => (last?.worktree_id === id ? last : undefined));
    },
  };
}

export type Group<Look extends { worktree_id: string }> = ReturnType<
  typeof createGroup<Look>
>;
