// What a project's lists in «Ждёт вас» say while the core answers late,
// refuses, or changes under a read. A list taken for read when it was not
// would tell the owner that nothing waits.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import type { CoreClient } from "../ipc/client";
import { openProjectReads } from "./project-reads";
import { createQueue } from "./reader";

const projectId = "01a254bc-f780-7006-8006-5eed00000001";
const taskId = "01a254bc-f780-7006-8006-5eed00000002";
const head = "b".repeat(40);
const base = "a".repeat(40);

type Answer = (args: Record<string, unknown>) => unknown;

/** A core connection that answers from `answers` and publishes by hand. */
function fakeCore(answers: Record<string, Answer>) {
  let listener: ((event: object) => void) | undefined;
  const asked: string[] = [];
  const client = {
    welcome: {
      core: { instance_id: "core" },
      principal: { kind: "owner", via: "peer" },
      grants: [{ ops: ["*"], scope: { kind: "all" } }],
    },
    onEvent(next: (event: object) => void) {
      listener = next;
      return () => {
        listener = undefined;
      };
    },
    async request(
      op: string,
      args: Record<string, unknown>,
      accept?: (result: unknown) => void,
    ) {
      asked.push(op);
      const result =
        op === "events.subscribe" ? { sub: 7 } : await answers[op]?.(args);
      if (result === undefined) throw new Error(`refused: ${op}`);
      accept?.(result);
      return result;
    },
  };
  return {
    client: client as unknown as CoreClient,
    asked,
    publish: (name: string, data: object) =>
      listener?.({ t: "evt", sub: 7, ev: 1, name, data }),
  };
}

const queues = () => ({ lists: createQueue(), checks: createQueue() });

const question = (id: string) => ({
  id,
  project_id: projectId,
  kind: "question",
  from: { kind: "cli", session: "lead" },
  to: { kind: "owner" },
});

test("a refused list says so, keeps its rows and reads again", async () => {
  let refuse = false;
  const core = fakeCore({
    "mail.list": () =>
      refuse ? undefined : { messages: [question("q1")], next: null },
    "task.list": () => ({ tasks: [], next: null }),
  });
  const reads = openProjectReads(
    core.client,
    projectId,
    { proposals: false, tasks: true },
    queues(),
  );
  await expect
    .poll(() => reads.questions?.latest())
    .toMatchObject({ state: "ready", rows: [{ id: "q1" }] });

  refuse = true;
  core.publish("mail.updated", { message: question("q2") });
  await expect
    .poll(() => reads.questions?.latest())
    .toMatchObject({ state: "failed", rows: [{ id: "q1" }] });
  // The other list of the project answered, so only this one failed.
  expect(reads.tasks?.latest().state).toBe("ready");

  refuse = false;
  reads.retry();
  await expect
    .poll(() => reads.questions?.latest().state, { interval: 1 })
    .toBe("ready");
  reads.close();
});

test("a change during a read is read after it", async () => {
  const waiting: (() => void)[] = [];
  let open = ["p1"];
  const core = fakeCore({
    "proposal.list": async () => {
      const proposals = open.map((id) => ({ id }));
      await new Promise<void>((resolve) => waiting.push(resolve));
      return { proposals, next_cursor: null };
    },
  });
  const reads = openProjectReads(
    core.client,
    projectId,
    { proposals: true, tasks: false },
    queues(),
  );
  await expect.poll(() => waiting.length).toBe(1);
  open = [];
  core.publish("owner_pages.changed", {
    project_id: projectId,
    section: "proposals",
  });
  waiting.shift()?.();
  await expect.poll(() => waiting.length).toBe(1);
  waiting.shift()?.();
  await expect
    .poll(() => reads.proposals?.latest())
    .toEqual({ state: "ready", rows: [] });
  reads.close();
});

test("a task counts as ready only while its check passes", async () => {
  let ready = false;
  const task = {
    id: taskId,
    project_id: projectId,
    key: "PAY-7",
    state: "open",
    step: "merge",
    head,
    ci: "none",
    stacked_on: null,
    updated_at: "2026-01-01T00:00:00.000Z",
    merge: null,
  };
  const core = fakeCore({
    "mail.list": () => ({ messages: [], next: null }),
    "task.list": () => ({ tasks: [{ ...task }], next: null }),
    "task.get": () => ({ task: { ...task } }),
    "merge.check": () => ({
      check: {
        project_id: projectId,
        target: "main",
        target_head: base,
        integration_head: head,
        ready,
        items: [],
        members: [
          {
            task_id: taskId,
            subject: { kind: "commit", base, head },
            items: [],
            covered_by: [],
            commits: [],
          },
        ],
        at: task.updated_at,
      },
    }),
  });
  const reads = openProjectReads(
    core.client,
    projectId,
    { proposals: false, tasks: true },
    queues(),
  );
  const verdict = () => {
    flush();
    return reads.checks().get(taskId)?.verdict;
  };
  await expect.poll(verdict).toBe("waits");
  ready = true;
  task.ci = "passed";
  core.publish("task.updated", { task: { ...task }, event: null });
  await expect.poll(verdict).toBe("ready");
  // Nothing about the task moved: it is not checked again.
  const checked = core.asked.filter((op) => op === "merge.check").length;
  core.publish("task.updated", { task: { ...task }, event: null });
  await expect
    .poll(() => core.asked.filter((op) => op === "task.list").length)
    .toBe(3);
  expect(core.asked.filter((op) => op === "merge.check")).toHaveLength(checked);
  reads.close();
});
