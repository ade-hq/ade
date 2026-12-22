// What a project's lists in «Ждёт вас» say while the core answers late,
// refuses, or changes under a read. A list taken for read when it was not
// would tell the owner that nothing waits.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import type { CoreClient } from "../ipc/client";
import { ciAwaitsOwner, ciStuck, openProjectReads } from "./project-reads";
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
        op === "events.subscribe" && !answers[op]
          ? { sub: 7 }
          : await answers[op]?.(args);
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

/** A project with one task at the step `merge`, as `now` says it stands. */
function mergeCore(now: { ready: boolean; ci: string }) {
  const task = () => ({
    id: taskId,
    project_id: projectId,
    key: "PAY-7",
    state: "open",
    step: "merge",
    head,
    ci: now.ci,
    stacked_on: null,
    updated_at: "2026-01-01T00:00:00.000Z",
    merge: null,
  });
  const core = fakeCore({
    "mail.list": () => ({ messages: [], next: null }),
    "task.list": () => ({ tasks: [task()], next: null }),
    "task.get": () => ({ task: task() }),
    "merge.check": () => ({
      check: {
        project_id: projectId,
        target: "main",
        target_head: base,
        integration_head: head,
        ready: now.ready,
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
        at: task().updated_at,
      },
    }),
  });
  return { core, task };
}

test("a task counts as ready only while its check passes", async () => {
  const now = { ready: false, ci: "none" };
  const { core, task } = mergeCore(now);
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
  now.ready = true;
  now.ci = "passed";
  core.publish("task.updated", { task: task(), event: null });
  await expect.poll(verdict).toBe("ready");
  // Nothing about the task moved: it is not checked again.
  const checked = core.asked.filter((op) => op === "merge.check").length;
  core.publish("task.updated", { task: task(), event: null });
  await expect
    .poll(() => core.asked.filter((op) => op === "task.list").length)
    .toBe(3);
  expect(core.asked.filter((op) => op === "merge.check")).toHaveLength(checked);
  reads.close();
});

test("after lost events a ready task is checked again, though it did not change", async () => {
  const now = { ready: true, ci: "passed" };
  const { core } = mergeCore(now);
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
  await expect.poll(verdict).toBe("ready");
  // Another task was merged in the gap: this one no longer fits the target.
  now.ready = false;
  core.publish("events.lagged", { cursor: { epoch: "core", ev: 9 } });
  await expect.poll(verdict).toBe("waits");
  reads.close();
});

test("stuck CI names the author of the last work, and leaves with its cause", async () => {
  const work = (id: string, role_id: string, purpose = "work") => ({
    id,
    purpose,
    holder: { kind: "role", role_id },
  });
  const now: { ci: string; ci_standing?: object; assignments: object[] } = {
    ci: "running",
    ci_standing: { state: "not_started", check: "gate" },
    assignments: [
      work("a3", "reviewer", "review"),
      work("a2", "second"),
      work("a1", "first"),
    ],
  };
  const task = () => ({
    id: taskId,
    project_id: projectId,
    state: "open",
    step: "lead",
    head,
    holder: null,
    ...now,
  });
  const core = fakeCore({
    "mail.list": () => ({ messages: [], next: null }),
    "task.list": () => ({ tasks: [task()], next: null }),
    "task.get": () => ({ task: task() }),
  });
  const reads = openProjectReads(
    core.client,
    projectId,
    { proposals: false, tasks: true },
    queues(),
  );
  const author = () => {
    flush();
    return reads.authors().get(taskId);
  };
  await expect.poll(author).toMatchObject({ state: "ready", roleId: "second" });
  const stuck = () => (reads.tasks?.latest().rows ?? []).filter(ciStuck);
  expect(stuck()).toHaveLength(1);

  // Another change of the task asks for nothing.
  const asked = core.asked.length;
  core.publish("task.updated", { task: task(), event: null });
  expect(core.asked).toHaveLength(asked);

  delete now.ci_standing;
  core.publish("task.updated", { task: task(), event: null });
  await expect.poll(author).toBeUndefined();
  expect(stuck()).toHaveLength(0);
  reads.close();
});

test("only an approval this owner can give waits for the owner", () => {
  const held = (can_approve?: boolean) =>
    ciAwaitsOwner({
      state: "open",
      ci: "missing",
      ci_standing: { state: "approval", can_approve },
    } as unknown as Parameters<typeof ciAwaitsOwner>[0]);
  expect([held(true), held(false), held()]).toEqual([true, false, false]);
});

test("65 projects stay within the core's limit of requests, and a closed one asks nothing", async () => {
  const limit = 64;
  const subscribed: unknown[] = [];
  let inFlight = 0;
  /** Answers late, and refuses what is over the limit, as the core does. */
  const late = (result: object) => async (args: Record<string, unknown>) => {
    if (inFlight >= limit) return undefined;
    inFlight += 1;
    if (!("state" in args)) subscribed.push(args.project_id);
    await new Promise((resolve) => setTimeout(resolve));
    inFlight -= 1;
    return result;
  };
  const core = fakeCore({
    "events.subscribe": late({ sub: 7 }),
    "proposal.list": late({ proposals: [], next_cursor: null }),
  });
  const shared = queues();
  const ids = Array.from({ length: 65 }, (_, index) => `project-${index}`);
  const open = (id: string) =>
    openProjectReads(
      core.client,
      id,
      { proposals: true, tasks: false },
      shared,
    );
  const feeds = ids.map(open);
  open("closed").close();
  const states = () =>
    new Set(feeds.map((feed) => feed.proposals?.latest().state));
  await expect
    .poll(() => states().has("loading"), { timeout: 4_000 })
    .toBe(false);
  expect(states()).toEqual(new Set(["ready"]));
  expect(subscribed).toEqual(ids);
  for (const feed of feeds) feed.close();
});
