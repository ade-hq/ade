import { type CoreClient } from "../ipc/client";
import type {
  Common_TaskDetail,
  Common_TaskSummary,
} from "../ipc/wire.generated";
import {
  approvalArgs,
  comparisonFor,
  dispatchContext,
  eligibleDispatchRoles,
  mergeChecksKey,
  permitsTaskAction,
  taskActionAttempt,
  TaskActionBlocked,
  type DispatchOptions,
  type DispatchPurpose,
  type MergeInspection,
  type TaskActionOperation,
  type TaskJournalActions,
} from "./task-actions";

interface ActionFeed {
  projectId: string;
  client(): CoreClient | undefined;
  ready(): boolean;
  version(taskId: string, merge: boolean): string;
  summaries(): Iterable<Common_TaskSummary>;
  refresh(taskId: string): void;
}

export function createTaskJournalActions(feed: ActionFeed): TaskJournalActions {
  const { projectId } = feed;
  const dispatches = new Map<
    string,
    ReturnType<typeof taskActionAttempt<"task.dispatch">>
  >();
  const approvals = new Map<
    string,
    ReturnType<typeof taskActionAttempt<"merge.approve">>
  >();
  const pendingMembers = new Map<string, string[]>();
  const dispatchFor = (id: string) => {
    const existing = dispatches.get(id);
    if (existing) return existing;
    const attempt = taskActionAttempt("task.dispatch");
    dispatches.set(id, attempt);
    return attempt;
  };
  const approvalFor = (id: string) => {
    const existing = approvals.get(id);
    if (existing) return existing;
    const attempt = taskActionAttempt("merge.approve");
    approvals.set(id, attempt);
    return attempt;
  };

  const identity = (client: CoreClient) => {
    const { principal } = client.welcome;
    const { installation_id, instance_id } = client.welcome.core;
    return JSON.stringify([
      installation_id ?? instance_id,
      principal.kind,
      principal.via,
      principal.device_id,
    ]);
  };

  const availability: TaskJournalActions["availability"] = (id, op) => {
    const client = feed.client();
    if (!client || !feed.ready()) return "disconnected";
    if (
      permitsTaskAction(client.welcome, op, projectId, [id]) &&
      permitsTaskAction(client.welcome, "task.get", projectId, [id]) &&
      (op === "merge.approve"
        ? permitsTaskAction(client.welcome, "merge.check", projectId, [id])
        : permitsTaskAction(client.welcome, "role.list", projectId, [id]) &&
          permitsTaskAction(client.welcome, "terminal.list", projectId, [id]))
    )
      return "ready";
    return client.welcome.principal.kind === "phone" ? "phoneDenied" : "denied";
  };

  const stamp: TaskJournalActions["stamp"] = (id, op) => {
    const client = feed.client();
    if (!client || availability(id, op) !== "ready") return undefined;
    return JSON.stringify([
      identity(client),
      feed.version(id, op === "merge.approve"),
    ]);
  };

  function start(id: string, op: TaskActionOperation) {
    const client = feed.client();
    const observed = stamp(id, op);
    if (!client || !observed)
      throw new TaskActionBlocked(
        availability(id, op) === "disconnected" ? "unavailable" : "denied",
      );
    function confirm(visible = () => true) {
      if (!visible() || feed.client() !== client || stamp(id, op) !== observed)
        throw new TaskActionBlocked("changed");
    }
    return { client, observed, confirm };
  }

  async function readTask(
    client: CoreClient,
    id: string,
    background = false,
  ): Promise<Common_TaskDetail> {
    const { task } = await client.request(
      "task.get",
      {
        task: { task_id: id },
      },
      undefined,
      { background },
    );
    if (task.project_id !== projectId || task.id !== id)
      throw new TaskActionBlocked("changed");
    return task;
  }

  async function readDispatch(
    client: CoreClient,
    id: string,
    purpose: DispatchPurpose,
    observed: string,
  ): Promise<DispatchOptions> {
    const [task, { roles }, { terminals }] = await Promise.all([
      readTask(client, id),
      client.request("role.list", {
        project_id: projectId,
        include_removed: false,
      }),
      client.request("terminal.list", { project_id: projectId }),
    ]);
    return {
      stamp: observed,
      context: dispatchContext(task),
      purpose,
      choices: eligibleDispatchRoles(
        task,
        purpose,
        roles,
        terminals,
        feed.summaries(),
      ),
    };
  }

  async function readMerge(
    client: CoreClient,
    id: string,
    observed: string,
    background = false,
  ): Promise<MergeInspection> {
    const task = await readTask(client, id, background);
    if (task.state !== "open" || task.board?.archived_at || !task.head)
      throw new TaskActionBlocked("unavailable");

    const chain = [task];
    let below = task.stacked_on;
    while (below) {
      const member = await readTask(client, below, background);
      if (member.state !== "open") break;
      if (chain.length === 10 || chain.some(({ id }) => id === member.id))
        throw new TaskActionBlocked("unavailable");
      chain.unshift(member);
      below = member.stacked_on;
    }

    const ids = chain.map(({ id }) => id);
    if (
      !permitsTaskAction(client.welcome, "merge.check", projectId, ids) ||
      !permitsTaskAction(client.welcome, "merge.approve", projectId, ids)
    )
      throw new TaskActionBlocked("denied");

    const { check } = await client.request(
      "merge.check",
      {
        project_id: projectId,
        task_ids: ids,
      },
      undefined,
      { background },
    );
    if (
      check.project_id !== projectId ||
      check.members.length !== chain.length ||
      check.members.some((member, index) => {
        const row = chain[index];
        return (
          !row ||
          member.task_id !== row.id ||
          member.subject.kind !== "commit" ||
          member.subject.head !== row.head
        );
      })
    )
      throw new TaskActionBlocked("changed");

    const comparison = comparisonFor(check, projectId, id, ids);
    const receipt = task.merge;
    const alreadyApproved =
      receipt?.state === "approved" &&
      !check.members.some((member) =>
        member.items.some((item) => item.evidence.review_hold),
      ) &&
      comparison &&
      receipt.project_id === projectId &&
      receipt.target_before === comparison.targetHead &&
      receipt.integration_head === comparison.integrationHead &&
      receipt.members.length === comparison.members.length &&
      receipt.members.every(({ task_id, subject }, index) => {
        const member = comparison.members[index];
        return (
          member?.taskId === task_id &&
          subject.kind === "commit" &&
          member.base === subject.base &&
          member.head === subject.head
        );
      });

    return {
      stamp: observed,
      check,
      comparison,
      taskKeys: Object.fromEntries(chain.map(({ id, key }) => [id, key])),
      receipt: alreadyApproved ? receipt : null,
    };
  }

  return {
    stamp,
    availability,
    async dispatchOptions(id, purpose) {
      const { client, observed, confirm } = start(id, "task.dispatch");
      const options = await readDispatch(client, id, purpose, observed);
      confirm();
      return options;
    },
    async dispatch(id, purpose, options, roleId, visible) {
      const attempt = dispatchFor(id);
      const { client, observed, confirm } = start(id, "task.dispatch");
      if (
        options.stamp !== observed ||
        options.purpose !== purpose ||
        attempt.busy()
      )
        throw new TaskActionBlocked("changed");
      const fresh = await readDispatch(client, id, purpose, observed);
      const selected = options.choices.find(({ id }) => id === roleId);
      const candidate = fresh.choices.find(({ id }) => id === roleId);
      confirm(visible);
      if (
        !candidate ||
        !selected ||
        fresh.context !== options.context ||
        selected.terminalId !== candidate.terminalId ||
        selected.generation !== candidate.generation ||
        selected.returning !== candidate.returning
      )
        throw new TaskActionBlocked("changed");
      await attempt.send(client, identity(client), {
        task_id: id,
        purpose,
        to: { kind: "role", role_id: roleId },
      });
      feed.refresh(id);
    },
    async checkMerge(id, background) {
      const { client, observed, confirm } = start(id, "merge.approve");
      const inspection = await readMerge(client, id, observed, background);
      confirm();
      return inspection;
    },
    async approve(id, inspection, displayed, visible) {
      const attempt = approvalFor(id);
      const { client, observed, confirm } = start(id, "merge.approve");
      if (
        observed !== inspection.stamp ||
        attempt.busy() ||
        !approvalArgs(inspection, displayed)
      )
        throw new TaskActionBlocked("changed");
      const fresh = await readMerge(client, id, observed);
      const args = approvalArgs(fresh, displayed);
      confirm(visible);
      if (
        !args ||
        mergeChecksKey(fresh.check) !== mergeChecksKey(inspection.check)
      )
        throw new TaskActionBlocked("changed");
      const members = args.members.map(({ task_id }) => task_id);
      if (
        [...pendingMembers].some(
          ([task, pending]) =>
            approvals.get(task)?.busy() &&
            pending.some((member) => members.includes(member)),
        )
      )
        throw new TaskActionBlocked("unavailable");
      pendingMembers.set(id, members);
      await attempt.send(client, identity(client), args);
      if (!attempt.busy()) pendingMembers.delete(id);
      feed.refresh(id);
    },
    dispatchOutcome(id) {
      const client = feed.client();
      return client && availability(id, "task.dispatch") === "ready"
        ? dispatches.get(id)?.outcome(identity(client))
        : undefined;
    },
    mergeOutcome(id) {
      const client = feed.client();
      return client && availability(id, "merge.approve") === "ready"
        ? approvals.get(id)?.outcome(identity(client))
        : undefined;
    },
    async reconcile(id, op) {
      const { client } = start(id, op);
      await (op === "task.dispatch" ? dispatches : approvals)
        .get(id)
        ?.reconcile(client, identity(client));
      if (op === "merge.approve" && !approvals.get(id)?.busy())
        pendingMembers.delete(id);
      feed.refresh(id);
    },
  };
}
