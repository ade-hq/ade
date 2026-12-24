// ADE-685: a removed folder whose branch the core kept (core-ipc.md 4.4.3).
import type { Worktrees_BranchOutcome } from "../ipc/wire.generated";
import { strings } from "../strings";

const text = strings.core.worktrees.branchKept;

export interface KeptBranch {
  line: string;
  /** Git's own words. */
  detail: string | null;
}

/** What the page says of the branch; null when it went or nobody asked for that. */
export function keptBranch(
  answer: Worktrees_BranchOutcome | undefined,
  branch: string | null,
  /** Whether the project's main branch is known. */
  mainKnown: boolean,
): KeptBranch | null {
  if (answer?.outcome !== "kept" || branch === null) return null;
  const { reason } = answer;
  switch (reason) {
    case "moved":
    case "checked_out":
      return { line: text[reason](branch), detail: null };
    case "git_failed":
      return { line: text.git_failed(branch), detail: answer.detail ?? null };
    case "not_merged":
      // Without a main branch the core had nothing to compare with.
      if (mainKnown) return { line: text.not_merged(branch), detail: null };
  }
  return { line: text.other(branch), detail: null };
}
