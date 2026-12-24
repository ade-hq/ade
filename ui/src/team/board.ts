import { CoreError } from "../ipc/client";
import type {
  Common_TaskBoardAssignee,
  Common_TaskBoardPatch,
  Common_TaskBoardStatus,
  Common_TaskEvent,
  Common_task_update_args,
} from "../ipc/wire.generated";
import { sentence } from "../format";
import { strings } from "../strings";
import type { TeamSession } from "./session";
import { stopWords, warningWords } from "./stop";
import { isClosed, type Task } from "./team-source";

export const columns = ["backlog", "todo", "in_progress", "done"] as const;
export type BoardStatus = Common_TaskBoardStatus;
export type Assignee = Common_TaskBoardAssignee;

export interface BoardDraft {
  title: string;
  body: string;
  parent: string;
  status: BoardStatus;
  labels: string;
  assignees: Assignee[];
  pullRequest: string;
  sprint: string;
}

export function boardDraft(task?: Task): BoardDraft {
  return {
    title: task?.title ?? "",
    body: task?.request?.body ?? "",
    parent: task?.parentId ?? "",
    status: task ? boardStatus(task) : "backlog",
    labels: task?.board?.labels.join("\n") ?? "",
    assignees:
      task?.board?.assignees.map((assignee) => ({ ...assignee })) ?? [],
    pullRequest: task?.board?.pull_request_url ?? "",
    sprint: task?.board?.sprint_id ?? "",
  };
}

export function boardLabels(input: string): string[] {
  return [
    ...new Set(
      input
        .split(/\r?\n/u)
        .map((label) => label.trim())
        .filter(Boolean),
    ),
  ];
}

export function boardEditPatch(
  before: BoardDraft,
  after: BoardDraft,
): Omit<Common_task_update_args, "task_id"> {
  const board: Common_TaskBoardPatch = {};
  const statusChanged = after.status !== before.status;
  if (statusChanged) board.status = after.status;
  if (JSON.stringify(after.assignees) !== JSON.stringify(before.assignees))
    board.assignees = after.assignees;
  const labels = boardLabels(after.labels);
  if (labels.join("\n") !== boardLabels(before.labels).join("\n"))
    board.labels = labels;
  const link = after.pullRequest.trim();
  if (link !== before.pullRequest.trim()) board.pull_request_url = link || null;
  if (after.sprint !== before.sprint) board.sprint_id = after.sprint || null;
  const title = after.title.trim();
  return {
    ...(statusChanged ? { board_before_id: null } : {}),
    ...(Object.keys(board).length ? { board } : {}),
    ...(title !== before.title.trim() ? { title } : {}),
    ...(after.body !== before.body ? { body: after.body } : {}),
    ...(after.parent !== before.parent
      ? { parent_id: after.parent || null }
      : {}),
  };
}

export function boardStatus(task: Task): BoardStatus {
  if (task.board) return task.board.status;
  if (isClosed(task)) return "done";
  if (!task.recordId && task.holder) return "in_progress";
  return "backlog";
}

export function boardOrder(a: Task, b: Task): number {
  return (
    (a.board?.position ?? 0) - (b.board?.position ?? 0) ||
    (a.recordId ?? a.id).localeCompare(b.recordId ?? b.id)
  );
}

export function assigneeKey(assignee: Assignee): string {
  return `${assignee.kind}:${assignee.id}`;
}

export function assigneeName(session: TeamSession, assignee: Assignee): string {
  return assignee.kind === "role"
    ? session.partyName(assignee.id)
    : (assignee.name ?? strings.team.board.person(assignee.id.slice(-8)));
}

export function boardAssignees(tasks: readonly Task[]): Assignee[] {
  const people = new Map<string, Assignee>();
  for (const task of tasks)
    for (const assignee of task.board?.assignees ?? [])
      if (!people.has(assigneeKey(assignee)))
        people.set(assigneeKey(assignee), assignee);
  return [...people.values()];
}

export function safePullRequest(link: string | undefined): string | null {
  if (!link) return null;
  try {
    const url = new URL(link);
    return url.protocol === "https:" && !url.username && !url.password
      ? url.href
      : null;
  } catch {
    return null;
  }
}

/** The visible link text in task detail, given a URL accepted by safePullRequest. */
export function pullRequestLabel(link: string): string {
  const url = new URL(link);
  const number =
    /\/(?:pull|pullrequest|pull-requests|merge_requests)\/(\d+)(?:\/|$)/u.exec(
      url.pathname,
    )?.[1];
  return number ? `#${number}` : url.hostname;
}

export function boardActivityText(event: Common_TaskEvent): string {
  const text = strings.team.board;
  const { board, fields } = event.data;
  // As it was then: the minutes of a silent agent stay.
  const then = Date.parse(event.at);
  const holder =
    event.kind === "worker_ended" && event.data.worker_ended
      ? stopWords(event.data.worker_ended, then)
      : event.kind === "worker_warned"
        ? warningWords(event.data.worker_warning, then)
        : null;
  let label = holder
    ? sentence(holder)
    : event.data.raised_to === "owner"
      ? text.raisedToOwner
      : text.events[event.kind];
  if (event.kind === "updated") {
    if (fields?.includes("board.archived_at")) label = text.taskArchived;
    else if (fields?.includes("board.status")) label = text.taskMoved;
    else if (fields?.includes("board.position")) label = text.reordered;
    else if (fields?.includes("not_done.seen_at")) label = text.notDoneSeen;
  }
  if (
    !board ||
    board.archived_at ||
    (fields?.length === 1 && fields[0] === "board.position")
  )
    return label;
  return `${label} · ${text.columns[board.status]}`;
}

export function boardError(error: unknown): string {
  const text = strings.team.board;
  if (!(error instanceof CoreError)) return text.offline;
  switch (error.code) {
    case "permission_denied":
    case "not_holder":
    case "capability_revoked":
      return text.denied;
    case "invalid_args":
    case "invalid_argument":
    case "invalid_input":
    case "conflict":
    case "invalid_state":
      return text.refused;
    default:
      return text.writeFailed;
  }
}
