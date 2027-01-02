import { flush } from "solid-js";
import { expect, test } from "vitest";
import { CoreHarness } from "../ipc/fake/harness";
import { fixtureWelcome } from "../ipc/fake/core";
import { language, setLanguage } from "../strings";
import type { Args } from "../ipc/wire";
import type {
  Common_AdapterRole,
  Common_TaskDetail,
  Common_TaskMergeCheck,
  Common_TaskMergeReceipt,
  Common_TaskQueuedDispatch,
  Common_Terminal,
  Wire,
} from "../ipc/wire.generated";
import {
  displayedComparison,
  eligibleDispatchRoles,
  permitsTaskAction,
} from "./task-actions";
import { createTaskJournalActions } from "./task-actions-core";
import { dispatchError, dispatchUnread } from "./task-actions-copy";

const at = "2026-01-01T00:00:00.000Z";
const projectId = "project";
const taskId = "task";
const base = "a".repeat(40);
const head = "b".repeat(40);
const nextHead = "c".repeat(40);
const task: Common_TaskDetail = {
  id: taskId,
  project_id: projectId,
  key: "TASK-1",
  title: "Example change",
  kind: "implementation",
  state: "open",
  step: "lead",
  status: "working",
  holder: {
    holder: { kind: "role", role_id: "lead" },
    purpose: "lead",
    assignment_id: "assignment",
  },
  parent_id: null,
  worktree_id: null,
  branch: "example",
  head,
  report_id: null,
  stacked_on: null,
  review: null,
  ci: "passed",
  outcome: null,
  created_at: at,
  updated_at: at,
  body: "",
  words: [],
  max_review_rounds: 2,
  created_by: { kind: "owner" },
  assignments: [],
  reviews: [],
  verifications: [],
  findings: [],
  same_maker: [],
  checks: [],
  merge: null,
  close: null,
  earlier_closes: [],
};
const role: Common_AdapterRole = {
  id: "worker",
  project_id: projectId,
  key: "worker",
  title: "Worker",
  client: "codex",
  model: null,
  effort: null,
  worktree_id: null,
  terminal_id: "terminal",
  session: null,
  history: [],
  state: "running",
  created_at: at,
  updated_at: at,
  removed_at: null,
};
const terminal: Common_Terminal = {
  id: "terminal",
  project_id: projectId,
  worktree_id: null,
  cwd: "/example",
  shell: { program: "/bin/sh", args: [] },
  title: "Worker",
  title_user: null,
  title_program: null,
  size: { rows: 24, cols: 80 },
  state: "running",
  generation: 1,
  process: null,
  exit: null,
  survivors: "none",
  output_epoch: fixtureWelcome.core.instance_id,
  seq_head: 0,
  attached: 0,
  position: 0,
  created_at: at,
};
const check: Common_TaskMergeCheck = {
  project_id: projectId,
  target: "main",
  target_head: base,
  integration_head: head,
  at,
  ready: true,
  items: [{ name: "ci_passed", state: "pass", reason: null, evidence: {} }],
  members: [
    {
      task_id: taskId,
      subject: { kind: "commit", base, head },
      items: [
        { name: "review_approved", state: "pass", reason: null, evidence: {} },
      ],
      covered_by: [],
      commits: [],
    },
  ],
};
const receipt: Common_TaskMergeReceipt = {
  id: "receipt",
  project_id: projectId,
  state: "approved",
  target: "main",
  target_before: base,
  integration_head: head,
  items: check.items,
  members: check.members,
  approved_by: { kind: "owner" },
  approved_at: at,
  method: null,
  commit: null,
  recorded_by: null,
  merged_at: null,
};
const denied: Wire["error"] = {
  code: "permission_denied",
  message: "Permission denied",
  retryable: false,
  admitted: false,
  details: {},
};

test("dispatch shows the general refusal for an unfamiliar idle reason", () => {
  const message = dispatchError({
    ...denied,
    code: "not_idle",
    message: "The agent did not confirm idle",
    details: { reason: "a_future_idle_reason" },
  });
  expect(message, "dispatch did not show the general idle refusal").toBe(
    "The agent could not take the task. Check its tab and dispatch the task again.",
  );
});

test("a refused queued dispatch tells the person that agents cannot start on the key yet", () => {
  const previous = language();
  const refusal: Wire["error"] = {
    ...denied,
    code: "account_unusable",
    details: { reason: "key_spending_off" },
  };
  try {
    setLanguage("en");
    flush();
    expect(dispatchError(refusal)).toBe(
      "adehq cannot start agents on this key yet. Choose another account.",
    );
    setLanguage("ru");
    flush();
    expect(dispatchError(refusal)).toBe(
      "adehq пока не запускает агентов на этом ключе. Выберите другой аккаунт.",
    );
  } finally {
    setLanguage(previous);
    flush();
  }
});

async function setup(
  dispatch: "immediate" | "queued" | "denied" | "lost" = "immediate",
  welcome = fixtureWelcome,
) {
  const core = new CoreHarness();
  let client = await core.connect(welcome);
  let current = task;
  let mergeCheck = check;
  let connection = 0;
  let revision = 0;
  let pendingOp = "";
  let selectedTerminal = terminal;
  const actions = createTaskJournalActions({
    projectId,
    client: () => client,
    ready: () => true,
    version: () => `${connection}:${revision}`,
    summaries: () => [current],
    refresh() {},
  });
  core.onRequest = (request) => {
    switch (request.op) {
      case "task.get": {
        const { task: ref } = request.args as Args<"task.get">;
        return core.reply(request, {
          task:
            "task_id" in ref && ref.task_id !== taskId
              ? { ...task, id: "lower", head: base, stacked_on: null }
              : current,
        });
      }
      case "role.list":
        return core.reply(request, { roles: [role] });
      case "terminal.list":
        return core.reply(request, { terminals: [selectedTerminal] });
      case "merge.check":
        return core.reply(request, { check: mergeCheck });
      case "merge.approve":
        return core.reply(request, { receipt, tasks: [current] });
      case "task.dispatch": {
        pendingOp = request.op_id ?? "";
        if (dispatch === "denied") return core.refuse(request, denied);
        if (dispatch === "lost") return core.disconnect();
        if (dispatch === "queued") {
          const queued_dispatch: Common_TaskQueuedDispatch = {
            op_id: pendingOp,
            task_id: taskId,
            target_role_id: role.id,
            dispatcher: { kind: "owner" },
            purpose: "work",
            attempt: 2,
            created_at: at,
            superseded_at: null,
            state: "queued",
            reason: "approval_pending",
          };
          return core.reply(request, { task: current, queued_dispatch });
        }
        return core.reply(request, {
          task: current,
          assignment_id: "new-assignment",
        });
      }
      case "operation.get":
        return core.reply(request, {
          operation: {
            op: "task.dispatch",
            op_id: pendingOp,
            state: "succeeded",
            result: { task: current, assignment_id: "reconciled-assignment" },
          },
        });
    }
    throw new Error(`Unexpected request ${request.op}`);
  };
  return {
    actions,
    requests: core.requests,
    async reconnect() {
      client = await core.connect(welcome);
      connection++;
    },
    updateTask(next: Common_TaskDetail, notify = true) {
      current = next;
      if (notify) revision++;
    },
    updateCheck(next: Common_TaskMergeCheck) {
      mergeCheck = next;
    },
    changeGeneration() {
      selectedTerminal = { ...terminal, generation: terminal.generation + 1 };
    },
  };
}

test("owner and paired phone require their own operation and scope for every member", async () => {
  const phone: Wire["welcome"] = {
    ...fixtureWelcome,
    principal: { kind: "phone", via: "phone-session" },
    grants: [
      {
        ops: ["task.get", "task.dispatch"],
        scope: { kind: "project", project_id: projectId },
      },
    ],
  };
  expect(permitsTaskAction(phone, "task.dispatch", projectId, [taskId])).toBe(
    true,
  );
  expect(permitsTaskAction(phone, "merge.approve", projectId, [taskId])).toBe(
    false,
  );
  expect(permitsTaskAction(phone, "task.dispatch", "elsewhere", [taskId])).toBe(
    false,
  );
  const scoped: Wire["welcome"] = {
    ...fixtureWelcome,
    grants: [
      {
        ops: ["merge.approve"],
        scope: { kind: "task", project_id: projectId, task: taskId },
      },
    ],
  };
  expect(
    permitsTaskAction(scoped, "merge.approve", projectId, [taskId, "other"]),
  ).toBe(false);
  const { actions, requests } = await setup("immediate", phone);
  expect(actions.availability(taskId, "merge.approve")).toBe("phoneDenied");
  await expect(actions.checkMerge(taskId)).rejects.toMatchObject({
    reason: "denied",
  });
  expect(requests).toEqual([]);
});

test("eligibility checks project, holder, role, busy assignment, worktree and return-stop", () => {
  const get = (choices: Common_AdapterRole[], terminals = [terminal]) =>
    eligibleDispatchRoles(task, "work", choices, terminals, []).map(
      ({ id }) => id,
    );
  expect(
    get([
      role,
      { ...role, id: "other", project_id: "other" },
      { ...role, id: "lead" },
    ]),
  ).toEqual(["worker"]);
  expect(get([role], [{ ...terminal, state: "exited" }])).toEqual([]);
  expect(
    get([role], [{ ...terminal, state: "exited", return_stop_pending: true }]),
  ).toEqual(["worker"]);
  expect(
    eligibleDispatchRoles(
      { ...task, worktree_id: "other" },
      "work",
      [role],
      [terminal],
      [],
    ),
  ).toEqual([]);
  expect(eligibleDispatchRoles(task, "lead", [role], [terminal], [])).toEqual(
    [],
  );
  expect(
    eligibleDispatchRoles(
      task,
      "work",
      [role],
      [terminal],
      [
        {
          ...task,
          id: "other",
          holder: {
            holder: { kind: "role", role_id: role.id },
            assignment_id: "busy",
            purpose: "review",
          },
        },
      ],
    ),
  ).toEqual([]);
});

test.each(["immediate", "queued", "denied"] as const)(
  "dispatch shows the %s outcome from the core",
  async (kind) => {
    const { actions, requests } = await setup(kind);
    const options = await actions.dispatchOptions(taskId, "work");
    await actions.dispatch(taskId, "work", options, role.id, () => true);
    expect(requests.filter(({ op }) => op === "task.dispatch")).toEqual([
      expect.objectContaining({
        args: {
          task_id: taskId,
          purpose: "work",
          to: { kind: "role", role_id: role.id },
        },
        op_id: expect.any(String),
      }),
    ]);
    const outcome = actions.dispatchOutcome(taskId);
    if (kind === "immediate")
      expect(outcome).toMatchObject({
        kind: "accepted",
        result: { assignment_id: "new-assignment" },
      });
    else if (kind === "queued")
      expect(outcome).toMatchObject({
        kind: "accepted",
        result: {
          queued_dispatch: { state: "queued", reason: "approval_pending" },
        },
      });
    else expect(outcome).toMatchObject({ kind: "refused", error: denied });
  },
);

test("a dropped dispatch response is reconciled by receipt without a second write", async () => {
  const { actions, requests, reconnect } = await setup("lost");
  const options = await actions.dispatchOptions(taskId, "work");
  await actions.dispatch(taskId, "work", options, role.id, () => true);
  const unknown = actions.dispatchOutcome(taskId);
  expect(unknown).toMatchObject({ kind: "unknown" });
  await reconnect();
  const fresh = await actions.dispatchOptions(taskId, "work");
  await expect(
    actions.dispatch(taskId, "work", fresh, role.id, () => true),
  ).rejects.toMatchObject({ reason: "changed" });
  await actions.reconcile(taskId, "task.dispatch");
  expect(requests.filter(({ op }) => op === "task.dispatch")).toHaveLength(1);
  expect(requests.at(-1)).toMatchObject({
    op: "operation.get",
    args: { op_id: unknown?.opId },
  });
  expect(actions.dispatchOutcome(taskId)).toMatchObject({
    kind: "accepted",
    result: { assignment_id: "reconciled-assignment" },
  });
});

test("fresh dispatch admission rejects a different role generation and a changed assignment", async () => {
  const { actions, requests, changeGeneration, updateTask } = await setup();
  const options = await actions.dispatchOptions(taskId, "work");
  changeGeneration();
  await expect(
    actions.dispatch(taskId, "work", options, role.id, () => true),
  ).rejects.toMatchObject({ reason: "changed" });
  const fresh = await actions.dispatchOptions(taskId, "work");
  updateTask(
    { ...task, holder: { ...task.holder!, assignment_id: "changed" } },
    false,
  );
  await expect(
    actions.dispatch(taskId, "work", fresh, role.id, () => true),
  ).rejects.toMatchObject({ reason: "changed" });
  expect(requests.filter(({ op }) => op === "task.dispatch")).toHaveLength(0);
});

test.each(["head", "members", "checks", "unmounted"] as const)(
  "approval refuses a stale comparison when %s changes",
  async (change) => {
    const { actions, requests, updateTask, updateCheck } = await setup();
    const inspection = await actions.checkMerge(taskId);
    const comparison = inspection.comparison!;
    const proof = displayedComparison(comparison, {
      [taskId]: { ...comparison.members[0]!, projectId },
    })!;
    if (change === "head") updateTask({ ...task, head: nextHead }, false);
    if (change === "members") {
      const lower = {
        ...check.members[0]!,
        task_id: "lower",
        subject: { kind: "commit", base: nextHead, head: base } as const,
      };
      updateTask({ ...task, stacked_on: lower.task_id }, false);
      updateCheck({
        ...check,
        target_head: nextHead,
        members: [lower, ...check.members],
      });
    }
    if (change === "checks")
      updateCheck({
        ...check,
        ready: false,
        items: [
          { name: "ci_passed", state: "fail", reason: "missing", evidence: {} },
        ],
      });
    await expect(
      actions.approve(taskId, inspection, proof, () => change !== "unmounted"),
    ).rejects.toMatchObject({ reason: "changed" });
    expect(
      requests.filter(
        ({ op }) => op.startsWith("merge.") && op !== "merge.check",
      ),
    ).toEqual([]);
  },
);

test("all exact members need proof, and approval returns the core receipt without applying a merge", async () => {
  const { actions, requests } = await setup();
  const inspection = await actions.checkMerge(taskId);
  const comparison = inspection.comparison!;
  expect(displayedComparison(comparison, {})).toBeNull();
  expect(
    displayedComparison(comparison, {
      [taskId]: { ...comparison.members[0]!, projectId, head: nextHead },
    }),
  ).toBeNull();
  expect(
    displayedComparison(
      {
        ...comparison,
        members: [{ taskId: "lower", base, head }, ...comparison.members],
      },
      {
        [taskId]: { ...comparison.members[0]!, projectId },
      },
    ),
  ).toBeNull();
  const proof = displayedComparison(comparison, {
    [taskId]: { ...comparison.members[0]!, projectId },
  })!;
  await actions.approve(taskId, inspection, proof, () => true);
  expect(
    requests.filter(
      ({ op }) => op.startsWith("merge.") && op !== "merge.check",
    ),
  ).toEqual([
    expect.objectContaining({
      op: "merge.approve",
      args: {
        project_id: projectId,
        integration_head: head,
        members: [{ task_id: taskId, head }],
      },
    }),
  ]);
  expect(actions.mergeOutcome(taskId)).toMatchObject({
    kind: "accepted",
    result: { receipt },
  });
});

test("an accepted unread dispatch names the agent and points to its existing restart action", () => {
  const previous = language();
  const unread = {
    role: "worker",
    title: "Worker",
    resume: true,
    resume_by_owner: false,
  };
  try {
    setLanguage("en");
    flush();
    expect(dispatchUnread(unread)).toBe(
      "Task assigned, but Worker will not read it on its own. In the agent’s tab, press ‘Restart the same session’ to start the task.",
    );
    expect(
      dispatchUnread({ ...unread, resume: false, resume_by_owner: true }),
    ).toContain("Ask the owner to restart the agent in the same session.");
    expect(dispatchUnread({ ...unread, resume: false })).toContain(
      "Check the agent’s tab before restarting.",
    );
    setLanguage("ru");
    flush();
    expect(dispatchUnread(unread)).toBe(
      "Задача назначена, но агент Worker сам её не прочитает. Во вкладке агента нажмите «Перезапустить ту же сессию», чтобы он начал задачу.",
    );
  } finally {
    setLanguage(previous);
    flush();
  }
});

test("a task whose agent waits for its payer says why and offers no restart", () => {
  const previous = language();
  const unread = {
    role: "worker",
    title: "Worker",
    resume: false,
    resume_by_owner: false,
  };
  const said = {
    en: {
      key: "Task assigned, but Worker will not read it on its own. Its work may be billed to an API key, not to the subscription. Decide in the agent’s tab whether it goes on.",
      unknown:
        "Task assigned, but Worker will not read it on its own. It is not known who pays for its work. Decide in the agent’s tab whether it goes on.",
      asking: "It waits: adehq is asking who pays for the agent’s work.",
    },
    ru: {
      key: "Задача назначена, но агент Worker сам её не прочитает. Его работа может оплачиваться по ключу API, а не по подписке. Решите во вкладке агента, продолжать ли ему.",
      unknown:
        "Задача назначена, но агент Worker сам её не прочитает. Неизвестно, кто оплачивает его работу. Решите во вкладке агента, продолжать ли ему.",
      asking: "Задача ждёт: adehq выясняет, кто оплачивает работу агента.",
    },
  } as const;
  try {
    for (const lang of ["en", "ru"] as const) {
      setLanguage(lang);
      flush();
      for (const kept of ["key", "unknown", "asking"] as const)
        expect(dispatchUnread({ ...unread, kept })).toBe(said[lang][kept]);
    }
  } finally {
    setLanguage(previous);
    flush();
  }
});
