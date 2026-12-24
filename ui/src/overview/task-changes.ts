import { CoreError } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type {
  Common_TaskDetail,
  Common_TaskMergeCheck,
  Common_TaskSummary,
} from "../ipc/wire.generated";

export type Revision = {
  project_id: string;
  task_id: string;
  base: string;
  head: string;
};

export type ChangeLine = {
  kind: "context" | "add" | "delete" | "hunk";
  old_line: number | null;
  new_line: number | null;
  text: string;
};

export type ChangeFile = {
  status: "added" | "deleted" | "modified" | "renamed";
  old_path: string | null;
  new_path: string | null;
  binary: boolean;
  truncated: boolean;
  lines: ChangeLine[];
};

export type TaskDiff = Revision & {
  files: ChangeFile[];
  truncated: boolean;
};

export type Operation =
  | "task.list"
  | "task.get"
  | "merge.check"
  | "task.diff"
  | "mail.send"
  | "role.list"
  | "worktree.changes"
  | "worktree.commits";

type LineMail = Args<"mail.send"> & {
  task_id: string;
  expected_task: { assignment_id: string; base: string; head: string };
};

export interface ChangesClient {
  supported: boolean;
  allowed(project: string, operation: Operation): boolean;
  list(args: Args<"task.list">): Promise<Result<"task.list">>;
  get(id: string): Promise<Result<"task.get">>;
  check(project: string, id: string): Promise<Result<"merge.check">>;
  diff(args: Revision): Promise<TaskDiff>;
  send(args: LineMail): Promise<Result<"mail.send">>;
}

export type Issue =
  | "offline"
  | "unsupported"
  | "denied"
  | "stale"
  | "noRevision"
  | "tooLarge"
  | "readError"
  | "refused"
  | "unknown"
  | "failed";

class ChangesError extends Error {
  constructor(readonly issue: Issue) {
    super(issue);
  }
}

/**
 * An agent has the handed-in task again and has committed since. Only its next
 * hand-in brings a comparison, so reading again does not help. A caller without
 * words of its own for this says "stale".
 */
export class WentOnError extends ChangesError {
  constructor() {
    super("stale");
  }
}

export function issueOf(error: unknown): Issue {
  if (error instanceof ChangesError) return error.issue;
  if (error instanceof CoreError) {
    switch (error.code) {
      case "permission_denied":
      case "unauthenticated":
      case "capability_revoked":
        return "denied";
      case "unsupported":
      case "unknown_op":
        return "unsupported";
      case "response_too_large":
      case "frame_too_large":
        return "tooLarge";
      case "stale_head":
      case "base_moved":
      case "not_found":
      case "conflict":
        return "stale";
    }
  }
  return "readError";
}

export function access(
  client: ChangesClient | undefined,
  project: string,
): Issue | undefined {
  if (!client) return "offline";
  if (!client.supported) return "unsupported";
  const reads = ["task.list", "task.get", "merge.check", "task.diff"] as const;
  if (!reads.every((op) => client.allowed(project, op))) return "denied";
}

const commit = /^[0-9a-f]{40}(?:[0-9a-f]{24})?$/;

export function comparable(task: Common_TaskSummary) {
  return Boolean(task.branch?.trim() && task.head && commit.test(task.head));
}

function requireCurrent(current: boolean): asserts current {
  if (!current) throw new ChangesError("stale");
}

/** Given to an agent, and not handed in by it yet. */
function inWork(task: Common_TaskSummary) {
  return task.state === "open" && task.holder?.purpose === "work";
}

// A task summary has no base. Use the member's computed comparison subject,
// including stacked tasks. Merge readiness is a separate decision.
export function revisionOf(
  project: string,
  task: Common_TaskSummary,
  check: Common_TaskMergeCheck,
): Revision {
  const member = check.members[0];
  const tips = member?.items.filter((item) => item.name === "head_is_tip");
  const tip = tips?.length === 1 ? tips[0] : undefined;
  requireCurrent(
    task.project_id === project &&
      comparable(task) &&
      check.project_id === project &&
      check.integration_head === task.head &&
      check.members.length === 1 &&
      member?.task_id === task.id &&
      member.subject.kind === "commit" &&
      member.subject.head === task.head &&
      commit.test(member.subject.base) &&
      member.subject.base.length === member.subject.head.length,
  );
  // The branch has another commit than the one that was handed in. Without an
  // agent at work that can be a lead's rebase or the work on another task.
  if (tip?.state === "fail" && tip.reason === "moved" && inWork(task))
    throw new WentOnError();
  requireCurrent(tip?.state === "pass");
  const { base, head } = member.subject;
  return { project_id: project, task_id: task.id, base, head };
}

type Recipient = { role_id: string; assignment_id: string };

export function recipient(task: Common_TaskDetail): Recipient | undefined {
  const current = task.holder;
  if (
    task.state !== "open" ||
    current?.holder.kind !== "role" ||
    !current.holder.role_id ||
    !current.assignment_id
  )
    return;
  // Parent assignments stay open while a child holds the task. Only the
  // unique open leaf can receive a comment.
  const open = task.assignments.filter((item) => item.state === "open");
  const parents = new Set(open.map((item) => item.parent_id));
  const leaves = open.filter((item) => !parents.has(item.id));
  const assignment = leaves[0];
  if (
    leaves.length !== 1 ||
    !assignment ||
    assignment.id !== current.assignment_id ||
    assignment.task_id !== task.id ||
    assignment.purpose !== current.purpose ||
    assignment.end !== null ||
    assignment.holder.kind !== "role" ||
    assignment.holder.role_id !== current.holder.role_id
  )
    return;
  return { role_id: assignment.holder.role_id, assignment_id: assignment.id };
}

export type Comparison = {
  diff: TaskDiff;
  branch: string;
  target?: Recipient;
};

function sameRevision(expected: Revision, actual: Revision) {
  return (
    expected.project_id === actual.project_id &&
    expected.task_id === actual.task_id &&
    expected.base === actual.base &&
    expected.head === actual.head
  );
}

/** Whether nothing changed that a comparison is made of. */
export function sameTask(
  expected: Common_TaskSummary,
  actual: Common_TaskSummary,
) {
  const before = expected.holder?.holder;
  const after = actual.holder?.holder;
  return (
    expected.project_id === actual.project_id &&
    expected.id === actual.id &&
    expected.state === actual.state &&
    expected.branch === actual.branch &&
    expected.head === actual.head &&
    expected.worktree_id === actual.worktree_id &&
    expected.stacked_on === actual.stacked_on &&
    before?.kind === after?.kind &&
    (before?.kind !== "role" ||
      (after?.kind === "role" && before.role_id === after.role_id)) &&
    expected.holder?.assignment_id === actual.holder?.assignment_id
  );
}

export async function compare(
  client: ChangesClient,
  project: string,
  selected: Common_TaskSummary,
  current: () => boolean,
  expected?: Revision,
): Promise<Comparison> {
  const blocked = access(client, project);
  if (blocked) throw new ChangesError(blocked);
  requireCurrent(current() && selected.project_id === project);
  if (!comparable(selected) || !selected.branch)
    throw new ChangesError("noRevision");
  const { check } = await client.check(project, selected.id);
  requireCurrent(current());
  const revision = revisionOf(project, selected, check);
  requireCurrent(!expected || sameRevision(expected, revision));
  const diff = await client.diff(revision);
  requireCurrent(
    current() &&
      sameRevision(revision, diff) &&
      Array.isArray(diff.files) &&
      diff.files.every((file) => Array.isArray(file.lines)),
  );
  const { task } = await client.get(selected.id);
  requireCurrent(current() && sameTask(selected, task));
  return { diff, branch: selected.branch, target: recipient(task) };
}

export type Side = "old" | "new";
export type Anchor = Revision &
  Recipient & {
    branch: string;
    path: string;
    side: Side;
    line: number;
  };

export function lineNumber(file: ChangeFile, line: ChangeLine, side: Side) {
  const old = side === "old";
  const path = old ? file.old_path : file.new_path;
  const number = old ? line.old_line : line.new_line;
  if (
    file.binary ||
    !path ||
    file.status === (old ? "added" : "deleted") ||
    (line.kind !== "context" && line.kind !== (old ? "delete" : "add")) ||
    !number ||
    !Number.isSafeInteger(number) ||
    number < 1
  )
    return;
  return number;
}

export function anchorFor(
  comparison: Comparison,
  file: ChangeFile,
  line: ChangeLine,
  side: Side,
): Anchor | undefined {
  const { diff, target, branch } = comparison;
  const path = side === "old" ? file.old_path : file.new_path;
  const number = lineNumber(file, line, side);
  if (!path || !number || !target) return;
  const { project_id, task_id, base, head } = diff;
  const anchor = {
    project_id,
    task_id,
    base,
    head,
    branch,
    ...target,
    path,
    side,
    line: number,
  };
  return uniqueLine(diff, anchor) ? anchor : undefined;
}

function uniqueLine(diff: TaskDiff, anchor: Anchor) {
  const files = diff.files.filter(
    (file) =>
      (anchor.side === "old" ? file.old_path : file.new_path) === anchor.path,
  );
  const file = files[0];
  return (
    files.length === 1 &&
    file?.lines.filter(
      (line) => lineNumber(file, line, anchor.side) === anchor.line,
    ).length === 1
  );
}

// Keep repository strings quoted as data. Never copy source text to mail.
export function commentText(anchor: Anchor, body: string) {
  return `Code review (location data only)\n${JSON.stringify(anchor)}\n\n${body.trim()}`;
}

export function fitsMail(anchor: Anchor, body: string) {
  return new TextEncoder().encode(commentText(anchor, body)).length <= 16_384;
}

export async function sendComment(
  client: ChangesClient,
  anchor: Anchor,
  body: string,
  current: () => boolean,
): Promise<"queued" | "accepted"> {
  const { project_id, task_id, base, head, role_id } = anchor;
  const blocked = access(client, project_id);
  if (blocked) throw new ChangesError(blocked);
  if (!client.allowed(project_id, "mail.send"))
    throw new ChangesError("denied");
  if (!body.trim() || !fitsMail(anchor, body))
    throw new ChangesError("refused");
  requireCurrent(current());
  // Check live Git first, then the journal. The core must compare expected_task
  // with the stored assignment and subject under the mail write lock.
  const diff = await client.diff({ project_id, task_id, base, head });
  requireCurrent(
    current() && sameRevision(anchor, diff) && uniqueLine(diff, anchor),
  );
  const { task } = await client.get(task_id);
  const target = recipient(task);
  requireCurrent(
    current() &&
      task.project_id === project_id &&
      task.id === task_id &&
      task.branch === anchor.branch &&
      task.head === head &&
      target?.role_id === role_id &&
      target.assignment_id === anchor.assignment_id,
  );
  const text = commentText(anchor, body);
  try {
    const { message } = await client.send({
      project_id,
      task_id,
      expected_task: { assignment_id: anchor.assignment_id, base, head },
      to: { kind: "role", role_id },
      kind: "note",
      text,
    });
    if (
      message.project_id === project_id &&
      message.task_id === task_id &&
      message.to.kind === "role" &&
      message.to.role_id === role_id &&
      message.kind === "note" &&
      message.text === text
    ) {
      switch (message.delivery.state) {
        case "queued":
          return "queued";
        case "delivered":
        case "acked":
          return "accepted";
        case "failed":
          throw new ChangesError("failed");
      }
    }
  } catch (error) {
    if (error instanceof ChangesError) throw error;
    if (error instanceof CoreError) {
      const issue = issueOf(error);
      if (issue === "denied" || issue === "stale")
        throw new ChangesError(issue);
      if (
        !error.payload.admitted &&
        !["op_in_progress", "op_id_expired", "op_id_conflict"].includes(
          error.code,
        )
      )
        throw new ChangesError("refused");
    }
  }
  throw new ChangesError("unknown");
}

export function stillAnchored(anchor: Anchor, view: Comparison) {
  return (
    sameRevision(anchor, view.diff) &&
    anchor.branch === view.branch &&
    anchor.role_id === view.target?.role_id &&
    anchor.assignment_id === view.target.assignment_id &&
    uniqueLine(view.diff, anchor)
  );
}

// Bound both the number of rendered rows and the text in an individual row.
export const lineLimit = 4096;
const pageSize = 80;

/** The files, or parts of long ones, that one page shows. */
export type FilePage<File extends ChangeFile> = {
  file: File;
  lines: ChangeLine[];
}[];

export function pagesOf<File extends ChangeFile>(diff: { files: File[] }) {
  const pages: FilePage<File>[] = [];
  let page: FilePage<File> = [];
  let room = 0;
  for (const file of diff.files) {
    let offset = 0;
    do {
      if (room < 2) {
        page = [];
        pages.push(page);
        room = pageSize;
      }
      const lines = file.lines.slice(offset, offset + room - 1);
      page.push({ file, lines });
      offset += lines.length;
      room -= lines.length + 1;
    } while (offset < file.lines.length);
  }
  return pages;
}

export function complete(diff: TaskDiff) {
  return (
    diff.truncated === false &&
    diff.files.every(
      (file) =>
        file.truncated === false &&
        file.binary === false &&
        (file.status === "added" || !!file.old_path) &&
        (file.status === "deleted" || !!file.new_path) &&
        file.lines.every(
          (line) =>
            line.text.length <= lineLimit &&
            (line.kind === "hunk" ||
              ((line.kind === "add" || !!lineNumber(file, line, "old")) &&
                (line.kind === "delete" || !!lineNumber(file, line, "new")))),
        ),
    )
  );
}
