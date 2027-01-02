import type { JSX } from "@solidjs/web";
import { createSignal } from "solid-js";
import { CoreError, prepareOperation, type CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type {
  Common_AdapterRole,
  Common_Error,
  Common_TaskDetail,
  Common_TaskMergeCheck,
  Common_TaskSummary,
  Common_Terminal,
  Wire,
} from "../ipc/wire.generated";
import { shownRoleTitle } from "./role-titles";

export type DispatchPurpose = Args<"task.dispatch">["purpose"];
export type TaskActionOperation = "task.dispatch" | "merge.approve";
type TaskOperation =
  | TaskActionOperation
  | "task.update"
  | "merge.check"
  | "task.get"
  | "role.list"
  | "terminal.list";
type Welcome = Pick<Wire["welcome"], "principal" | "grants">;

export function permitsTaskAction(
  welcome: Welcome,
  op: TaskOperation,
  projectId: string,
  taskIds: readonly string[],
): boolean {
  const { principal, grants } = welcome;
  if (principal.kind !== "owner" && principal.kind !== "phone") return false;
  return taskIds.every((id) =>
    grants.some(({ ops, scope }) => {
      if (!ops.includes("*") && !ops.includes(op)) return false;
      return (
        scope.kind === "all" ||
        (scope.kind === "project" && scope.project_id === projectId) ||
        (scope.kind === "task" &&
          op !== "role.list" &&
          op !== "terminal.list" &&
          scope.project_id === projectId &&
          scope.task === id)
      );
    }),
  );
}

export interface DispatchChoice {
  id: string;
  title: string;
  generation: number;
  terminalId: string;
  returning: boolean;
}

export interface DispatchOptions {
  stamp: string;
  context: string;
  purpose: DispatchPurpose;
  choices: DispatchChoice[];
}

export function dispatchContext(task: Common_TaskDetail): string {
  return JSON.stringify([
    task.id,
    task.project_id,
    task.updated_at,
    task.state,
    task.holder,
    task.head,
    task.report_id,
    task.worktree_id,
    task.branch,
    task.stacked_on,
    task.queued_dispatches?.filter((item) => item.state === "queued"),
  ]);
}

export function eligibleDispatchRoles(
  task: Common_TaskDetail,
  purpose: DispatchPurpose,
  roles: readonly Common_AdapterRole[],
  terminals: readonly Common_Terminal[],
  summaries: Iterable<Common_TaskSummary>,
): DispatchChoice[] {
  if (
    task.state !== "open" ||
    task.board?.archived_at ||
    (task.holder &&
      task.holder.purpose !== "plan" &&
      task.holder.purpose !== "lead") ||
    (purpose === "lead" && task.holder && task.holder.purpose !== "plan") ||
    (purpose === "review" && !task.head && !task.report_id) ||
    task.queued_dispatches?.some((item) => item.state === "queued")
  )
    return [];

  const busy = new Set<string>();
  for (const summary of summaries) {
    const current = summary.holder;
    if (
      summary.state === "open" &&
      current?.holder.kind === "role" &&
      (current.purpose === "work" || current.purpose === "review")
    )
      busy.add(current.holder.role_id);
  }
  const byId = new Map(terminals.map((terminal) => [terminal.id, terminal]));
  return roles.flatMap((role) => {
    if (
      role.project_id !== task.project_id ||
      role.removed_at !== null ||
      role.state === "never_started" ||
      (task.holder?.holder.kind === "role" &&
        task.holder.holder.role_id === role.id) ||
      (purpose === "lead"
        ? (role.control?.set ?? role.key) !== "lead"
        : busy.has(role.id))
    )
      return [];
    const terminal = role.terminal_id ? byId.get(role.terminal_id) : undefined;
    if (!terminal || terminal.project_id !== task.project_id) return [];
    const returning =
      purpose !== "lead" && terminal.return_stop_pending === true;
    if (
      !returning &&
      terminal.state !== "running" &&
      terminal.state !== "starting"
    )
      return [];
    if (
      purpose === "work" &&
      task.worktree_id &&
      task.worktree_id !== (terminal.worktree_id ?? role.worktree_id)
    )
      return [];
    return [
      {
        id: role.id,
        title: shownRoleTitle(role),
        generation: terminal.generation,
        terminalId: terminal.id,
        returning,
      },
    ];
  });
}

export interface MergeComparison {
  projectId: string;
  taskId: string;
  targetHead: string;
  integrationHead: string;
  members: { taskId: string; base: string; head: string }[];
}

export interface DisplayedMergeComparison {
  kind: "displayed";
  comparison: MergeComparison;
}

export interface TaskInspectionSubject {
  projectId: string;
  taskId: string;
  base: string;
  head: string;
}

/** The named TaskInspection from the task changes view supplies this slot. */
export type TaskInspectionSlot = (
  props: TaskInspectionSubject & {
    onInspected: (subject: TaskInspectionSubject | null) => void;
  },
) => JSX.Element;

export function displayedComparison(
  comparison: MergeComparison,
  displayed: Readonly<Record<string, TaskInspectionSubject | undefined>>,
): DisplayedMergeComparison | null {
  return comparison.members.every(({ taskId, base, head }) => {
    const subject = displayed[taskId];
    return (
      subject?.projectId === comparison.projectId &&
      subject.taskId === taskId &&
      subject.base === base &&
      subject.head === head
    );
  })
    ? { kind: "displayed", comparison }
    : null;
}

export interface MergeInspection {
  stamp: string;
  check: Common_TaskMergeCheck;
  comparison: MergeComparison | null;
  taskKeys: Readonly<Record<string, string>>;
  receipt: Result<"merge.approve">["receipt"] | null;
}

export function comparisonFor(
  check: Common_TaskMergeCheck,
  projectId: string,
  taskId: string,
  taskIds: readonly string[],
): MergeComparison | null {
  if (
    check.project_id !== projectId ||
    !check.target_head ||
    !check.integration_head ||
    check.members.length !== taskIds.length ||
    taskIds.at(-1) !== taskId
  )
    return null;

  const members: MergeComparison["members"] = [];
  for (const [index, member] of check.members.entries()) {
    if (member.task_id !== taskIds[index] || member.subject.kind !== "commit")
      return null;
    const { base, head } = member.subject;
    if (base !== (members.at(-1)?.head ?? check.target_head)) return null;
    members.push({ taskId: member.task_id, base, head });
  }
  if (members.at(-1)?.head !== check.integration_head) return null;
  return {
    projectId,
    taskId,
    targetHead: check.target_head,
    integrationHead: check.integration_head,
    members,
  };
}

export function sameComparison(
  a: MergeComparison,
  b: MergeComparison,
): boolean {
  return (
    a.projectId === b.projectId &&
    a.taskId === b.taskId &&
    a.targetHead === b.targetHead &&
    a.integrationHead === b.integrationHead &&
    a.members.length === b.members.length &&
    a.members.every((member, index) => {
      const other = b.members[index];
      return (
        other &&
        member.taskId === other.taskId &&
        member.base === other.base &&
        member.head === other.head
      );
    })
  );
}

export function mergeChecksKey(check: Common_TaskMergeCheck): string {
  return JSON.stringify([
    check.project_id,
    check.target,
    check.target_head,
    check.integration_head,
    check.ready,
    check.items,
    check.members,
  ]);
}

export function approvalArgs(
  inspection: MergeInspection,
  displayed: DisplayedMergeComparison | null,
): Args<"merge.approve"> | null {
  const { comparison, check } = inspection;
  if (
    !comparison ||
    displayed?.kind !== "displayed" ||
    !sameComparison(comparison, displayed.comparison) ||
    !check.ready ||
    inspection.receipt ||
    [...check.items, ...check.members.flatMap((member) => member.items)].some(
      ({ state }) => state !== "pass" && state !== "not_required",
    )
  )
    return null;
  return {
    project_id: comparison.projectId,
    integration_head: comparison.integrationHead,
    members: comparison.members.map(({ taskId, head }) => ({
      task_id: taskId,
      head,
    })),
  };
}

export type ActionOutcome<T> =
  | { kind: "sending" | "unknown" | "notAdmitted"; opId: string }
  | { kind: "refused"; opId: string; error: Common_Error }
  | { kind: "accepted"; opId: string; result: T };

export function unresolved<T>(outcome: ActionOutcome<T> | undefined): boolean {
  return outcome?.kind === "sending" || outcome?.kind === "unknown";
}

export class TaskActionBlocked extends Error {
  constructor(readonly reason: "changed" | "unavailable" | "denied") {
    super(reason);
  }
}

/** A write gets one attempt. After a lost response only its receipt is read. */
export function taskActionAttempt<K extends TaskActionOperation>(op: K) {
  const [state, setState] = createSignal<ActionOutcome<Result<K>>>();
  let owner: string | undefined;
  let looking = false;
  const outcome = (identity: string) => {
    const current = state();
    return identity === owner ? current : undefined;
  };
  return {
    outcome,
    busy: () => unresolved(state()),
    async send(client: CoreClient, identity: string, args: Args<K>) {
      if (unresolved(state())) throw new TaskActionBlocked("unavailable");
      const request = prepareOperation(op, args);
      const opId = request.opId;
      owner = identity;
      setState({ kind: "sending", opId });
      try {
        const result = await request.attempt(client);
        setState({ kind: "accepted", opId, result });
      } catch (error) {
        if (error instanceof CoreError && error.code !== "op_in_progress")
          setState({ kind: "refused", opId, error: error.payload });
        else setState({ kind: "unknown", opId });
      }
    },
    async reconcile(client: CoreClient, identity: string) {
      const pending = outcome(identity);
      if (looking || pending?.kind !== "unknown") return;
      looking = true;
      const { opId } = pending;
      try {
        const { operation } = await client.request("operation.get", {
          op_id: opId,
        });
        if (operation.op !== op || operation.op_id !== opId) return;
        if (operation.state === "succeeded" && operation.result)
          setState({
            kind: "accepted",
            opId,
            result: operation.result as Result<K>,
          });
        else if (operation.state === "failed" && operation.error)
          setState({ kind: "refused", opId, error: operation.error });
      } catch (error) {
        if (error instanceof CoreError && error.code === "not_found")
          setState({ kind: "notAdmitted", opId });
      } finally {
        looking = false;
      }
    },
  };
}

export interface TaskJournalActions {
  stamp(taskId: string, op: TaskActionOperation): string | undefined;
  availability(
    taskId: string,
    op: TaskActionOperation,
  ): "ready" | "disconnected" | "denied" | "phoneDenied";
  dispatchOptions(
    taskId: string,
    purpose: DispatchPurpose,
  ): Promise<DispatchOptions>;
  dispatch(
    taskId: string,
    purpose: DispatchPurpose,
    options: DispatchOptions,
    roleId: string,
    visible: () => boolean,
  ): Promise<void>;
  checkMerge(taskId: string, background?: boolean): Promise<MergeInspection>;
  approve(
    taskId: string,
    inspection: MergeInspection,
    displayed: DisplayedMergeComparison,
    visible: () => boolean,
  ): Promise<void>;
  dispatchOutcome(
    taskId: string,
  ): ActionOutcome<Result<"task.dispatch">> | undefined;
  mergeOutcome(
    taskId: string,
  ): ActionOutcome<Result<"merge.approve">> | undefined;
  reconcile(taskId: string, op: TaskActionOperation): Promise<void>;
}
