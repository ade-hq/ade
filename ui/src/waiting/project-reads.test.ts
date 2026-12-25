// What a project's lists in «Ждёт вас» say while the core answers late,
// refuses, or changes under a read. A list taken for read when it was not
// would tell the owner that nothing waits.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import { CoreError, type CoreClient } from "../ipc/client";
import { ciAwaitsOwner, inUse, openProjectReads } from "./project-reads";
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
    publish: (name: string, data: object, sub = 7) =>
      listener?.({ t: "evt", sub, ev: 1, name, data }),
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

test("the next connection shows the rows of the last one until it has its own (ADE-658)", async () => {
  const mail = (id: string) => ({ messages: [question(id)], next: null });
  const offers = { proposals: false, tasks: true };
  const tasks = () => ({ tasks: [], next: null });
  const last = openProjectReads(
    fakeCore({ "mail.list": () => mail("q1"), "task.list": tasks }).client,
    projectId,
    offers,
    queues(),
  );
  await expect.poll(() => last.questions?.latest().state).toBe("ready");
  last.close();

  let answer = (_page: object) => {};
  const asked = new Promise<object>((resolve) => (answer = resolve));
  const reads = openProjectReads(
    fakeCore({ "mail.list": () => asked, "task.list": tasks }).client,
    projectId,
    offers,
    queues(),
    last,
  );
  expect(reads.questions?.latest()).toMatchObject({
    state: "loading",
    rows: [{ id: "q1" }],
  });
  answer(mail("q2"));
  await expect
    .poll(() => reads.questions?.latest())
    .toMatchObject({ state: "ready", rows: [{ id: "q2" }] });
  reads.close();
});

/** A hand-in of `taskId` that its lead has not read, once it went up. */
const unreadEvent = (id: string) => ({
  id,
  project_id: projectId,
  task_id: taskId,
  kind: "notice",
  from: { kind: "core" },
  to: { kind: "role", role_id: "lead" },
  raised: { to: "owner", at: "2026-12-23T06:00:00.000Z" },
});

test("what went up to the owner comes and goes with its own message and its task", async () => {
  const lists: { questions: object[]; unread: object[] } = {
    questions: [],
    unread: [],
  };
  const core = fakeCore({
    "mail.list": (args) => ({
      messages: args.unread_raised ? lists.unread : lists.questions,
      next: null,
    }),
    "task.list": () => ({ tasks: [], next: null }),
  });
  const reads = openProjectReads(
    core.client,
    projectId,
    { proposals: false, tasks: true },
    queues(),
  );
  const ids = (list: "questions" | "unread") => () => {
    const { state, rows } = reads[list]!.latest();
    return [state, ...rows.map((row) => row.id)];
  };
  await expect.poll(ids("unread")).toEqual(["ready"]);

  const asked = {
    ...question("q1"),
    task_id: taskId,
    to: { kind: "role", role_id: "lead" },
    raised: { to: "owner", at: "2026-12-23T06:00:00.000Z" },
  };
  lists.questions = [asked];
  core.publish("mail.updated", { message: asked });
  await expect.poll(ids("questions")).toEqual(["ready", "q1"]);
  lists.unread = [unreadEvent("n1")];
  core.publish("mail.updated", { message: unreadEvent("n1") });
  await expect.poll(ids("unread")).toEqual(["ready", "n1"]);

  // The lead read it: the core publishes the notice, still with its step.
  lists.unread = [];
  core.publish("mail.updated", { message: unreadEvent("n1") });
  await expect.poll(ids("unread")).toEqual(["ready"]);
  // The work ended with the question open, and no message says so.
  lists.questions = [];
  const task = { id: taskId, project_id: projectId, state: "closed" };
  core.publish("task.updated", { task, event: null });
  await expect.poll(ids("questions")).toEqual(["ready"]);
  reads.close();
});

test("a core without the list of unread events names nobody, any other refusal is said", async () => {
  const refusal = (code: string) =>
    new CoreError({
      code,
      message: "refused",
      retryable: false,
      admitted: false,
      details: {},
    });
  for (const [code, state] of [
    ["invalid_argument", "ready"],
    ["store_unavailable", "failed"],
  ] as const) {
    const core = fakeCore({
      "mail.list": (args) => {
        if (args.unread_raised) throw refusal(code);
        return { messages: [question("q1")], next: null };
      },
      "task.list": () => ({ tasks: [], next: null }),
    });
    const reads = openProjectReads(
      core.client,
      projectId,
      { proposals: false, tasks: true },
      queues(),
    );
    await expect
      .poll(() => reads.unread?.latest())
      .toEqual({ state, rows: [] });
    await expect
      .poll(() => reads.questions?.latest())
      .toMatchObject({ state: "ready", rows: [{ id: "q1" }] });
    reads.close();
  }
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

test("what a return left out is listed past the merge, until the person has seen it", async () => {
  const at = "2026-12-24T06:00:00.000Z";
  const items = ["Export: no access to the storage"];
  const task = (more: object) => ({
    id: taskId,
    project_id: projectId,
    state: "open",
    title: "Search",
    ...more,
  });
  let listed: object[] = [];
  const core = fakeCore({
    "mail.list": () => ({ messages: [], next: null }),
    "task.list": (args) => ({
      tasks: args.not_done && args.state === "all" ? listed : [],
      next: null,
    }),
  });
  const reads = openProjectReads(
    core.client,
    projectId,
    { proposals: false, tasks: true, notDone: true },
    queues(),
  );
  const shown = () => {
    const { state, rows } = reads.notDone!.latest();
    return [state, ...rows.map((row) => [row.state, row.not_done?.items])];
  };
  const publish = (changed: object) =>
    core.publish("task.updated", { task: changed, event: null });
  await expect.poll(shown).toEqual(["ready"]);

  const returned = task({ not_done: { items, at } });
  listed = [returned];
  publish(returned);
  await expect.poll(shown).toEqual(["ready", ["open", items]]);

  // Another change of the task asks for nothing, the merge neither.
  const asked = () => core.asked.filter((op) => op === "task.list").length;
  const before = asked();
  const merged = task({ state: "closed", not_done: { items, at } });
  publish({ ...returned, status: "waiting" });
  expect(asked()).toBe(before);
  publish(merged);
  expect(shown()).toEqual(["ready", ["open", items]]);

  // The press names the return, so the same list of a later one is read anew.
  const later = "2026-01-02T00:00:00.000Z";
  listed = [{ ...merged, not_done: { items, at: later } }];
  publish(listed[0]!);
  await expect
    .poll(() => reads.notDone!.latest().rows[0]?.not_done?.at)
    .toBe(later);

  listed = [];
  publish({ ...merged, not_done: { items, at: later, seen_at: later } });
  await expect.poll(shown).toEqual(["ready"]);
  reads.close();
});

test("a core without «not done» is not asked for it", async () => {
  const core = fakeCore({
    "mail.list": () => ({ messages: [], next: null }),
    "task.list": (args) =>
      args.not_done ? undefined : { tasks: [], next: null },
  });
  const reads = openProjectReads(
    core.client,
    projectId,
    { proposals: false, tasks: true, notDone: false },
    queues(),
  );
  await expect.poll(() => reads.tasks?.latest().state).toBe("ready");
  expect(reads.notDone).toBeNull();
  expect(core.asked.filter((op) => op === "task.list")).toHaveLength(1);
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

type Row = Parameters<typeof ciAwaitsOwner>[0];
const row = (ci: Partial<Row>) => ({ state: "open", ...ci }) as Row;

test("red or stalled CI waits for the owner while no role that was told runs", () => {
  const running =
    (...roles: string[]) =>
    (role: string) =>
      roles.includes(role);
  for (const ci of [
    { ci: "failed" },
    {
      ci: "running",
      ci_standing: { state: "no_change", check: "gate", since: "", url: "" },
    },
  ] as const) {
    const told = row({ ...ci, ci_told: ["author", "policy-pm"] });
    expect(ciAwaitsOwner(told, running("author"))).toBe(false);
    expect(ciAwaitsOwner(told, running("policy-pm"))).toBe(false);
    // Another PM of the project and other workers were not told.
    expect(ciAwaitsOwner(told, running("other-pm", "worker"))).toBe(true);
    expect(ciAwaitsOwner(told, running())).toBe(true);
    expect(ciAwaitsOwner(row({ ...ci, ci_told: [] }), running())).toBe(true);
    // A core that does not say who was told.
    expect(ciAwaitsOwner(row(ci), running())).toBe(false);
  }
});

test("only an approval this owner can give waits for the owner", () => {
  const held = (can_approve?: boolean) =>
    ciAwaitsOwner(
      row({
        ci: "missing",
        ci_standing: {
          state: "approval",
          check: "gate",
          since: "",
          url: "",
          ...(can_approve === undefined ? {} : { can_approve }),
        },
      }),
      () => true,
    );
  expect([held(true), held(false), held()]).toEqual([true, false, false]);
});

test("red CI leaves with its cause, and nobody asks for the task itself", async () => {
  const now: Partial<Row> = { ci: "failed", ci_told: ["author"] };
  const task = () => ({
    ...row(now),
    id: taskId,
    project_id: projectId,
    step: "lead",
    head,
  });
  const core = fakeCore({
    "mail.list": () => ({ messages: [], next: null }),
    "task.list": () => ({ tasks: [task()], next: null }),
  });
  const reads = openProjectReads(
    core.client,
    projectId,
    { proposals: false, tasks: true },
    queues(),
  );
  const waits = () =>
    reads.tasks
      ?.latest()
      .rows.filter((item) => ciAwaitsOwner(item, () => false)).length;
  await expect.poll(waits).toBe(1);

  // Another change of the task asks for nothing.
  const asked = core.asked.length;
  core.publish("task.updated", { task: task(), event: null });
  expect(core.asked).toHaveLength(asked);

  now.ci = "passed";
  delete now.ci_told;
  core.publish("task.updated", { task: task(), event: null });
  await expect.poll(waits).toBe(0);
  expect(core.asked).not.toContain("task.get");
  reads.close();
});

test("a task that is handed on, renamed or closed is read again", async () => {
  const holder = (role_id: string) => ({
    holder: { kind: "role", role_id },
    assignment_id: "assignment",
    purpose: "work",
  });
  let task: Record<string, unknown> = {
    id: taskId,
    project_id: projectId,
    state: "open",
    step: "work",
    title: "First title",
    holder: holder("lead"),
    head: null,
  };
  const core = fakeCore({
    "mail.list": () => ({ messages: [], next: null }),
    "task.list": () => ({
      tasks: task.state === "open" ? [task] : [],
      next: null,
    }),
  });
  const turns = queues();
  /** Every read of a list that was asked for so far has ended. */
  const settled = () =>
    new Promise<void>((done) => {
      turns.lists(() => Promise.resolve(done()));
    });
  const listReads = () => core.asked.filter((op) => op === "task.list").length;
  const reads = openProjectReads(
    core.client,
    projectId,
    { proposals: false, tasks: true },
    turns,
  );
  const rows = () => reads.tasks?.latest().rows;
  await expect.poll(rows).toMatchObject([{ holder: holder("lead") }]);

  const change = (next: object) => {
    task = { ...task, ...next };
    core.publish("task.updated", { task, event: null });
  };
  change({ holder: holder("worker") });
  await expect.poll(rows).toMatchObject([{ holder: holder("worker") }]);
  change({ title: "Second title" });
  await expect.poll(rows).toMatchObject([{ title: "Second title" }]);
  await settled();
  const before = listReads();
  // Overview shows nothing of this change, so it asks for no read. The turn
  // ends before the task closes: two reads at once would become one.
  change({ updated_at: "2026-12-23T06:00:00.000Z", comment_count: 3 });
  await settled();
  change({ state: "closed", holder: null });
  await expect.poll(rows).toEqual([]);
  await settled();
  expect(listReads()).toBe(before + 1);
  reads.close();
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

// Event: the person removes the only account of the second provider. The core
// says that an account went, on the window's own subscription, and no more.
test("the steps are read again when an account goes or comes, and name the places nobody can review", async () => {
  let one_maker = false;
  const place = (branch: string | null, step: string, lost: boolean) => ({
    branch,
    strictness: { step, by: { kind: "owner" }, at: "2026-12-25T04:00:00.000Z" },
    one_maker: lost,
  });
  const core = fakeCore({
    "mail.list": () => ({ messages: [], next: null }),
    "task.list": () => ({ tasks: [], next: null }),
    "strictness.get": () => ({
      places: [place(null, "careful", one_maker), place("try", "draft", false)],
      makers: ["anthropic"],
    }),
  });
  const reads = openProjectReads(
    core.client,
    projectId,
    { proposals: false, tasks: true, strictness: true },
    queues(),
  );
  const lost = () => {
    const { state, rows } = reads.lostProvider!.latest();
    return [state, ...rows.map(({ places }) => places.map((p) => p.branch))];
  };
  const asked = () => core.asked.filter((op) => op === "strictness.get").length;
  await expect.poll(lost).toEqual(["ready"]);

  const own = 3;
  const antigravity = (group: string) => ({
    account: {
      id: "a3",
      client: "antigravity",
      limits: { windows: [{ name: `${group}.weekly` }] },
    },
  });
  one_maker = true;
  core.publish("account.removed", { account_id: "a1" }, own);
  await expect.poll(lost).toEqual(["ready", [null]]);
  one_maker = false;
  core.publish("account.added", { account: { id: "a2" } }, own);
  await expect.poll(lost).toEqual(["ready"]);
  // Antigravity alone has both makers while its limits name the second group.
  one_maker = true;
  core.publish("account.removed", { account_id: "a2" }, own);
  await expect.poll(lost).toEqual(["ready", [null]]);
  for (const [group, one] of [
    ["Claude and GPT models", false],
    ["Gemini Models", true],
    ["Claude and GPT models", false],
  ] as const) {
    one_maker = one;
    core.publish("account.updated", antigravity(group), own);
    await expect.poll(lost).toEqual(one ? ["ready", [null]] : ["ready"]);
  }

  // The accounts another project may use are none of this one's.
  const before = asked();
  const allows = (project_id: string) =>
    core.publish("account.project.updated", { settings: { project_id } }, own);
  allows("another");
  core.publish("account.updated", antigravity("Claude and GPT models"), own);
  await new Promise((resolve) => setTimeout(resolve));
  expect(asked()).toBe(before);
  one_maker = true;
  allows(projectId);
  await expect.poll(lost).toEqual(["ready", [null]]);
  expect(asked()).toBe(before + 1);

  one_maker = false;
  core.publish("strictness.updated", { project_id: projectId });
  await expect.poll(lost).toEqual(["ready"]);
  reads.close();
});

test("a project is in use with an open task or an agent at work, and quiet without", () => {
  type Tasks = Parameters<typeof inUse>[0];
  type Tabs = Parameters<typeof inUse>[1];
  const task = (state: string, archived_at: string | null = null) =>
    [{ state, board: { archived_at } }] as unknown as Tasks;
  const tab = (state: string, agent: string | null) =>
    [{ state, agent: agent && { state: agent } }] as unknown as Tabs;
  expect(inUse([], [])).toBe(false);
  expect(inUse(task("open"), [])).toBe(true);
  expect(inUse(task("closed"), [])).toBe(false);
  expect(inUse(task("open", "2026-12-25T04:00:00.000Z"), [])).toBe(false);
  expect(inUse([], tab("running", "waiting_input"))).toBe(true);
  expect(inUse([], tab("starting", "starting"))).toBe(true);
  expect(inUse([], tab("running", "ended"))).toBe(false);
  expect(inUse([], tab("lost", "running"))).toBe(false);
  // A shell of the person's own.
  expect(inUse([], tab("running", null))).toBe(false);
});
