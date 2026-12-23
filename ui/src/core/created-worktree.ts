import type { Worktree } from "../data/projects-source";

/**
 * The task whose worktree the form made last, while the core lists that
 * worktree: once it is removed, «создан» is no longer true.
 */
export function createdStillListed(
  task: string | null,
  worktrees: readonly Pick<Worktree, "task">[] | null,
): string | null {
  return task !== null && worktrees?.some((each) => each.task === task)
    ? task
    : null;
}
