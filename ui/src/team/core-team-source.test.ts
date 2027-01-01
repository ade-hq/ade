import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, describe, expect, test } from "vitest";
import { CoreNotReady, type CoreSource } from "../data/core-source";
import { CoreError, type CoreClient } from "../ipc/client";
import { CoreHarness, type Request } from "../ipc/fake/harness";
import { fixtureWelcome } from "../ipc/fake/core";
import type {
  Common_AdapterRole,
  Common_TaskBoard,
  Common_TaskDetail,
  Common_TaskEvent,
  Common_TaskMail,
  Common_TaskSummary,
} from "../ipc/wire.generated";
import type { ServerFrame } from "../ipc/wire";
import { createCoreTeamSource } from "./core-team-source";
import type { Task, TeamChange } from "./team-source";

// ADE-171 reviews 1 and 2: the core-backed team on a fake core. A read that
// started before a newer change never replaces it; a note is not sent on a
// later connection, nor before that connection's rows are read; mail never
// stands in for a task's summary; a stack's lower task re-reads the open
// upper one; a change of status alone re-reads the holder's stop; the
// team's size follows the roles topic; a question keeps its task after a
// reconnect.

const projectId = "01a254bc-f780-7001-8001-0000000000a1";
const at = "2026-12-13T00:00:00.000Z";
const welcome = { ...fixtureWelcome, features: ["tasks"] };
/** Longer than the window's settle time before it reads an open task. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 400));
const tick = () => new Promise((resolve) => setTimeout(resolve, 30));

function summary(
  id: string,
  key: string,
  more: Partial<Common_TaskSummary> = {},
): Common_TaskSummary {
  return {
    id,
    project_id: projectId,
    key,
    title: key,
    kind: "implementation",
    state: "open",
    step: "lead",
    status: "working",
    // The lead's: only work and review are read for a stop on each connection.
    holder: {
      holder: { kind: "role", role_id: "w1" },
      assignment_id: `assignment-${id}`,
      purpose: "lead",
    },
    parent_id: null,
    worktree_id: null,
    branch: null,
    head: null,
    report_id: null,
    stacked_on: null,
    review: null,
    ci: "none",
    outcome: null,
    created_at: at,
    updated_at: at,
    ...more,
  };
}

function detail(
  base: Common_TaskSummary,
  more: Partial<Common_TaskDetail> = {},
): Common_TaskDetail {
  return {
    ...base,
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
    ...more,
  };
}

/** A worker's open assignment, stopped at `ended` or going on. */
function work(task: Common_TaskSummary, ended: string | null) {
  return detail(task, {
    assignments: [
      {
        id: `assignment-${task.id}`,
        task_id: task.id,
        parent_id: null,
        holder: { kind: "role", role_id: "w1" },
        purpose: "work",
        attempt: 1,
        by: { kind: "owner" },
        note: null,
        subject: null,
        continues: null,
        same_maker_id: null,
        state: "open",
        end: null,
        worker_ended: ended
          ? { reason: "turn_ended", evidence: "turn_report", at: ended }
          : null,
        generations: [],
        started_at: at,
      },
    ],
  });
}

/** Mail of the project, to the owner unless `to` says otherwise. */
function mail(
  id: string,
  taskId: string | null,
  more: Partial<Common_TaskMail> = {},
): Common_TaskMail {
  return {
    id,
    project_id: projectId,
    task_id: taskId,
    origin: { installation_id: "01a254bc-f780-7001-8001-0000000000c1" },
    from: {
      kind: "role",
      role_id: "pm",
      terminal_id: "01a254bc-f780-7001-8001-0000000000d1",
      generation: 1,
    },
    to: { kind: "owner" },
    kind: "question",
    notice: null,
    text: "Пустой список значит любой адрес?",
    reply_to: null,
    sent_at: at,
    delivery: {
      state: "delivered",
      reach: "owner",
      deliveries: 1,
      delivered_at: at,
      acked_at: null,
      nudge: null,
      failed: null,
    },
    ...more,
  };
}

/** A role of the project as the `roles` topic keeps it. */
function role(id: string, title: string): Common_AdapterRole {
  return {
    id,
    project_id: projectId,
    title,
  } as unknown as Common_AdapterRole;
}

/**
 * A core that answers each read from its tables. `task.get`, and the ops in
 * `holding`, wait in `held` until the test answers them.
 */
class FakeCore {
  readonly harness = new CoreHarness();
  readonly held: Request[] = [];
  tasks: Common_TaskSummary[] = [];
  questions: Common_TaskMail[] = [];
  /** Tasks' messages, read a page at a time as the core pages them. */
  thread: Common_TaskMail[] = [];
  readonly details = new Map<string, Common_TaskDetail>();
  holdReads = false;
  readonly holding = new Set<string>();
  private ev = 1;

  constructor() {
    this.harness.onRequest = (request) => {
      if (
        (request.op === "task.get" && this.holdReads) ||
        this.holding.has(request.op)
      ) {
        this.held.push(request);
        return;
      }
      if (request.op === "task.get" && !this.detailOf(request)) {
        // As the core says it to the owner (ipc/mod.rs `not_found`).
        const { task } = request.args as {
          task: { task_id?: string; key?: string };
        };
        this.harness.refuse(request, {
          code: "not_found",
          message: "No such entity",
          retryable: false,
          admitted: false,
          details: { kind: "task", id: task.task_id ?? task.key ?? "" },
        });
        return;
      }
      this.harness.reply(request, this.answer(request));
    };
  }

  /** Answers the held requests of `op` with what the tables say now. */
  answerHeld(op: string) {
    for (const request of this.held.filter((item) => item.op === op)) {
      this.held.splice(this.held.indexOf(request), 1);
      this.harness.reply(request, this.answer(request));
    }
  }

  answer(request: Request): object {
    switch (request.op) {
      case "events.subscribe":
        return { sub: 7 };
      case "task.list":
        return { tasks: this.tasks, next: null };
      case "mail.list": {
        const args = request.args as {
          to_owner?: boolean;
          task_id?: string;
          limit?: number;
          before?: string;
        };
        if (args.to_owner) return { messages: this.questions };
        // mail.rs: newest first, at most 100 a page whatever is asked.
        const older = this.thread
          .filter(
            (item) =>
              item.task_id === args.task_id &&
              (!args.before || item.id < args.before),
          )
          .sort((a, b) => b.id.localeCompare(a.id));
        const page = older.slice(0, Math.min(args.limit ?? 100, 100));
        return {
          messages: page,
          next: older.length > page.length ? (page.at(-1)?.id ?? null) : null,
        };
      }
      case "role.list":
        return { roles: [] };
      case "task.policy.get":
        return { policy: { ci: { mode: "all" } } };
      case "task.get":
        return { task: this.detailOf(request) };
      case "task.events":
        return { events: [] };
      case "merge.check":
        return { check: null };
      default:
        return {};
    }
  }

  detailOf(request: Request) {
    const { task } = request.args as {
      task: { task_id: string } | { project_id: string; key: string };
    };
    if ("task_id" in task) return this.details.get(task.task_id);
    return [...this.details.values()].find(
      (item) => item.project_id === task.project_id && item.key === task.key,
    );
  }

  /** Answers a held `task.get` with what `detail` is now. */
  release(request: Request, detail: Common_TaskDetail) {
    this.harness.reply(request, { task: detail });
  }

  updated(task: Common_TaskSummary, event: Common_TaskEvent | null = null) {
    this.harness.frame({
      t: "evt",
      sub: 7,
      ev: ++this.ev,
      name: "task.updated",
      data: { task, event },
    } as unknown as ServerFrame);
  }

  mailUpdated(message: Common_TaskMail) {
    this.harness.frame({
      t: "evt",
      sub: 7,
      ev: ++this.ev,
      name: "mail.updated",
      data: { message },
    } as unknown as ServerFrame);
  }

  reads(id: string) {
    return this.harness.requests.filter(
      (request) =>
        request.op === "task.get" &&
        (request.args as { task: { task_id: string } }).task.task_id === id,
    ).length;
  }

  sent(op: string) {
    return this.harness.requests.filter((request) => request.op === op);
  }
}

const stops: (() => void)[] = [];
afterEach(() => {
  for (const stop of stops.splice(0)) stop();
});

/** The source on `core`, watched; the changes it gave in order. */
async function follow(core: FakeCore, more: Partial<CoreSource> = {}) {
  const [current, setCurrent] = createSignal<CoreClient | undefined>(undefined);
  const source = createCoreTeamSource({
    currentClient: current,
    ...more,
  } as unknown as CoreSource);
  const link = source.link?.(projectId);
  if (!link) throw new Error("the core-backed source has no link");
  const changes: TeamChange[] = [];
  stops.push(link.watch((change) => changes.push(change)));
  setCurrent(await core.harness.connect(welcome));
  flush();
  await tick();
  const connect = async (next: FakeCore | null) => {
    setCurrent(next ? await next.harness.connect(welcome) : undefined);
    flush();
    await tick();
  };
  return { source, link, changes, connect };
}

/** The last change of `kind` the source gave. */
function lastOf<K extends TeamChange["kind"]>(
  changes: TeamChange[],
  kind: K,
): Extract<TeamChange, { kind: K }> | undefined {
  return changes
    .filter(
      (change): change is Extract<TeamChange, { kind: K }> =>
        change.kind === kind,
    )
    .at(-1);
}

/** The last task the source gave for `key`. */
function last(changes: TeamChange[], key: string): Task | undefined {
  return changes
    .filter(
      (change): change is Extract<TeamChange, { kind: "task" }> =>
        change.kind === "task" && change.task.id === key,
    )
    .at(-1)?.task;
}

describe("the core-backed team source", () => {
  test("a read that started before a newer change does not replace it (B1)", async () => {
    const core = new FakeCore();
    const before = summary("t1", "ALPHA-1");
    core.tasks = [before];
    core.details.set("t1", detail(before));
    const { link, changes } = await follow(core);

    core.holdReads = true;
    link.open("ALPHA-1");
    await settle();
    expect(core.held).toHaveLength(1);

    // The lead hands the task to another worker while the read is out.
    const after = summary("t1", "ALPHA-1", {
      holder: {
        holder: { kind: "role", role_id: "w2" },
        assignment_id: "assignment-t1-2",
        purpose: "lead",
      },
    });
    core.updated(after);
    await tick();
    expect(last(changes, "ALPHA-1")?.holder).toBe("w2");

    const [stale] = core.held.splice(0, 1);
    if (stale) core.release(stale, detail(before));
    await tick();
    expect(last(changes, "ALPHA-1")?.holder).toBe("w2");
  });

  test("a note written without the core is refused and never sent later (B1)", async () => {
    const first = new FakeCore();
    const task = summary("t1", "ALPHA-1");
    first.tasks = [task];
    const { link, connect } = await follow(first);

    await connect(null);
    const outcome = link
      .write("ALPHA-1", "Пустой список значит любой адрес")
      .then(
        () => "sent",
        (error: unknown) => error,
      );

    // The core comes back with another holder on the task.
    const second = new FakeCore();
    second.tasks = [
      summary("t1", "ALPHA-1", {
        holder: {
          holder: { kind: "role", role_id: "w2" },
          assignment_id: "assignment-t1-2",
          purpose: "lead",
        },
      }),
    ];
    await connect(second);
    expect(await outcome).toBeInstanceOf(CoreNotReady);
    expect(first.sent("mail.send")).toHaveLength(0);
    expect(second.sent("mail.send")).toHaveLength(0);

    // Sent again once the task was read: it goes to the holder shown now.
    await link.write("ALPHA-1", "Пустой список значит любой адрес");
    const [mail] = second.sent("mail.send");
    expect(mail?.args).toMatchObject({ to: { kind: "role", role_id: "w2" } });
  });

  test("an open task re-reads when the task below it in its stack changes (B5)", async () => {
    const core = new FakeCore();
    const lower = summary("t1", "ALPHA-1", { head: "a1" });
    const upper = summary("t2", "ALPHA-2", { head: "b2", stacked_on: "t1" });
    core.tasks = [lower, upper];
    core.details.set("t1", detail(lower));
    core.details.set("t2", detail(upper));
    const { link } = await follow(core);

    link.open("ALPHA-2");
    await settle();
    const opened = core.reads("t2");
    expect(opened).toBeGreaterThan(0);

    core.updated(summary("t1", "ALPHA-1", { head: "a2" }));
    await settle();
    expect(core.reads("t2")).toBe(opened + 1);
  });

  test("a change of status alone reads the holder's stop again (B6)", async () => {
    const core = new FakeCore();
    const task = summary("t1", "ALPHA-1", {
      step: "worker",
      holder: {
        holder: { kind: "role", role_id: "w1" },
        assignment_id: "assignment-t1",
        purpose: "work",
      },
    });
    core.tasks = [task];
    core.details.set("t1", work(task, "2026-12-13T00:05:00.000Z"));
    const { changes } = await follow(core);
    await tick();
    expect(last(changes, "ALPHA-1")?.holderEnded).toBeTruthy();

    // The worker goes on: the core clears the stop without a journal row.
    core.details.set("t1", work(task, null));
    core.updated(task, null);
    await tick();
    await tick();
    expect(last(changes, "ALPHA-1")?.holderEnded).toBeNull();
  });

  test("the row says why the holder stopped, also when no journal row told it (ADE-522)", async () => {
    const core = new FakeCore();
    const task = summary("t1", "ALPHA-1", {
      step: "worker",
      status: "waiting",
      holder: {
        holder: { kind: "role", role_id: "w1" },
        assignment_id: "assignment-t1",
        purpose: "work",
      },
    });
    const stopped = (
      why: Partial<
        NonNullable<Common_TaskDetail["assignments"][number]["worker_ended"]>
      >,
    ) => {
      const record = work(task, "2026-12-13T00:05:00.000Z");
      const open = record.assignments[0]!;
      return {
        ...record,
        assignments: [
          { ...open, worker_ended: { ...open.worker_ended!, ...why } },
        ],
      };
    };
    core.tasks = [task];
    core.details.set("t1", work(task, null));
    const { changes } = await follow(core);
    const why = () => last(changes, "ALPHA-1")?.holderStop;
    const published = async (event: Common_TaskEvent | null) => {
      core.updated(task, event);
      await tick();
      await tick();
    };

    // A recovery failed: the core writes the stop again and no journal row.
    core.details.set("t1", stopped({ reason: "exited" }));
    await published(null);
    expect(last(changes, "ALPHA-1")?.holderEnded).toBeTruthy();
    expect(why()).toMatchObject({ reason: "exited" });

    // What is learned later about the same stop reaches the row too.
    const until = "2026-12-13T05:00:00.000Z";
    core.details.set("t1", stopped({ reason: "at_limit" }));
    await published(null);
    expect(why()).not.toHaveProperty("until");
    core.details.set("t1", stopped({ reason: "at_limit", until }));
    await published(null);
    expect(why()).toMatchObject({ reason: "at_limit", until });

    // A journal row carries the reason itself, a newer core's too.
    const reads = core.reads("t1");
    const newer = { reason: "moved_to_the_moon", evidence: "turn_report", at };
    await published({
      n: 1,
      task_id: "t1",
      project_id: projectId,
      kind: "worker_ended",
      by: { kind: "core" },
      at,
      data: { assignment_id: "assignment-t1", worker_ended: newer },
    } as unknown as Common_TaskEvent);
    expect(why()).toEqual(newer);
    expect(core.reads("t1")).toBe(reads);
  });

  test("a warning stands on the row until the core says that it is over (ADE-524)", async () => {
    const core = new FakeCore();
    const holder = (assignment: string) => ({
      holder: { kind: "role", role_id: "w1" } as const,
      assignment_id: assignment,
      purpose: "work" as const,
    });
    const task = summary("t1", "ALPHA-1", {
      step: "worker",
      holder: holder("assignment-t1"),
    });
    type Warning = NonNullable<
      Common_TaskDetail["assignments"][number]["worker_warning"]
    >;
    const refusals: Warning = { kind: "refusals", since: at, at, count: 3 };
    const silent: Warning = { kind: "silent", since: at, at };
    const warned = (warning?: Warning) => {
      const record = work(task, null);
      const open = record.assignments[0]!;
      return {
        ...record,
        assignments: [
          { ...open, ...(warning ? { worker_warning: warning } : {}) },
        ],
      };
    };
    core.tasks = [task];
    core.details.set("t1", warned());
    const { changes } = await follow(core);
    const shown = () => last(changes, "ALPHA-1")?.holderWarning;
    let n = 0;
    const published = async (
      row: Common_TaskSummary,
      kind?: Common_TaskEvent["kind"],
      data: Common_TaskEvent["data"] = {},
    ) => {
      const event = {
        n: ++n,
        task_id: "t1",
        project_id: projectId,
        by: { kind: "core" } as const,
        at,
        data: { assignment_id: "assignment-t1", ...data },
      };
      core.updated(row, kind ? { ...event, kind } : null);
      await tick();
      await tick();
    };

    // The journal row carries the first one itself.
    const reads = core.reads("t1");
    await published(task, "worker_warned", { worker_warning: refusals });
    expect(shown()).toEqual(refusals);
    expect(core.reads("t1")).toBe(reads);

    // Of two the core says which one is shown.
    core.details.set("t1", warned(silent));
    await published(task, "worker_warned", { worker_warning: silent });
    expect(shown()).toEqual(silent);

    // The silence ends without a row, and the refusals still stand.
    core.details.set("t1", warned(refusals));
    await published(task);
    expect(shown()).toEqual(refusals);
    await published(task, "updated", { comment: "Still counting" });
    expect(shown()).toEqual(refusals);

    // Another assignment begins without one.
    core.details.set("t1", warned());
    await published(
      { ...task, holder: holder("assignment-t1-2") },
      "dispatched",
      { assignment_id: "assignment-t1-2" },
    );
    expect(shown()).toBeNull();
    expect(last(changes, "ALPHA-1")?.holderEnded).toBeFalsy();
  });

  test("board activity preserves a stopped worker until its execution resumes", async () => {
    const core = new FakeCore();
    const assignmentId = "assignment-t1";
    const initialBoard: Common_TaskBoard = {
      status: "in_progress",
      position: 0,
      assignees: [],
      labels: [],
      sprint_id: null,
      archived_at: null,
    };
    const task = summary("t1", "ALPHA-1", {
      step: "worker",
      holder: {
        holder: { kind: "role", role_id: "w1" },
        assignment_id: assignmentId,
        purpose: "work",
      },
      board: initialBoard,
    });
    core.tasks = [task];
    core.details.set(task.id, work(task, null));
    const { changes } = await follow(core);
    const holderEnded = () => last(changes, task.key)?.holderEnded;
    let n = 0;
    const publish = (
      row: Common_TaskSummary,
      kind: Common_TaskEvent["kind"],
      data: Common_TaskEvent["data"],
    ) => {
      core.updated(row, {
        n: ++n,
        task_id: row.id,
        project_id: row.project_id,
        kind,
        by: { kind: "core" },
        at,
        data,
      });
      return tick();
    };

    await publish(task, "worker_ended", { assignment_id: assignmentId });
    const stoppedAt = holderEnded();
    expect(stoppedAt).toBeTruthy();

    await publish(task, "updated", { comment: "Still waiting" });
    expect(holderEnded()).toBe(stoppedAt);

    const board: Common_TaskBoard = { ...initialBoard, status: "todo" };
    const moved = { ...task, board };
    await publish(moved, "updated", { board, fields: ["board.status"] });
    expect(holderEnded()).toBe(stoppedAt);

    const archived = { ...board, archived_at: at };
    const archivedTask = { ...moved, board: archived };
    await publish(archivedTask, "updated", {
      board: archived,
      fields: ["board.archived_at"],
    });
    expect(holderEnded()).toBe(stoppedAt);

    await publish(archivedTask, "session_changed", { assignment_id: "other" });
    expect(holderEnded()).toBe(stoppedAt);
    await publish(archivedTask, "session_changed", {
      assignment_id: assignmentId,
    });
    expect(holderEnded()).toBeNull();
  });

  test("mail during a reconnect's reads never keeps the older holder (B1, round 2)", async () => {
    const first = new FakeCore();
    first.tasks = [summary("t1", "ALPHA-1")];
    const { link, changes, connect } = await follow(first);
    await connect(null);
    expect(lastOf(changes, "ready")?.ready).toBe(false);

    // The lead handed the task to another role while the window was away.
    const second = new FakeCore();
    const handed = summary("t1", "ALPHA-1", {
      holder: {
        holder: { kind: "role", role_id: "w2" },
        assignment_id: "assignment-t1-2",
        purpose: "lead",
      },
    });
    second.tasks = [handed];
    second.holding.add("task.list");
    await connect(second);
    // A delivery of the task's mail comes while the list is read.
    second.mailUpdated(
      mail("m1", "t1", {
        kind: "note",
        from: { kind: "owner" },
        to: { kind: "role", role_id: "w1" },
      }),
    );
    await tick();
    expect(lastOf(changes, "ready")?.ready).toBe(false);
    second.answerHeld("task.list");
    await tick();

    // The listed summary is the row, and only then may the owner write.
    expect(last(changes, "ALPHA-1")?.holder).toBe("w2");
    expect(lastOf(changes, "ready")?.ready).toBe(true);
    await link.write("ALPHA-1", "Пустой список значит любой адрес");
    const [note] = second.sent("mail.send");
    expect(note?.args).toMatchObject({ to: { kind: "role", role_id: "w2" } });
  });

  test("the team's size follows the roles topic (B3, round 2)", async () => {
    const core = new FakeCore();
    core.tasks = [summary("t1", "ALPHA-1")];
    const [roles, setRoles] = createSignal<readonly Common_AdapterRole[]>([
      role("lead", "Лид"),
    ]);
    const { changes } = await follow(core, {
      liveRoles: (id: string) =>
        roles().filter((item) => item.project_id === id),
    });
    expect(lastOf(changes, "names")?.roles).toBe(1);

    // A role added on «Агенты» counts at once, with its name.
    setRoles([role("lead", "Лид"), role("w1", "Воркер 1")]);
    flush();
    await tick();
    expect(lastOf(changes, "names")?.roles).toBe(2);
    expect(lastOf(changes, "names")?.names["w1"]).toBe("Воркер 1");

    // A role removed leaves the count.
    setRoles([role("lead", "Лид")]);
    flush();
    await tick();
    expect(lastOf(changes, "names")?.roles).toBe(1);
  });

  test("a changed step has the merge rules read again, also one changed while away (ADE-694)", async () => {
    const core = new FakeCore();
    const { source, connect } = await follow(core);
    const revision = () => source.policyRevision?.(projectId) ?? Number.NaN;
    const changed = async (project_id: string) => {
      core.harness.frame({
        t: "evt",
        sub: 7,
        ev: 900,
        name: "strictness.updated",
        data: { project_id },
      } as unknown as ServerFrame);
      flush();
      await tick();
    };
    // The first read of the page is no change.
    expect(revision()).toBe(0);

    await changed("01a254bc-f780-7001-8001-0000000000a2");
    expect(revision()).toBe(0);
    await changed(projectId);
    expect(revision()).toBe(1);

    // A role has read of it: who has not is asked again, the rules are not.
    const steps = () => source.strictness?.revision(projectId);
    expect(steps()).toBe(1);
    core.harness.frame({
      t: "evt",
      sub: 7,
      ev: 901,
      name: "mail.updated",
      data: {
        message: {
          project_id: projectId,
          task_id: null,
          kind: "notice",
          from: { kind: "core" },
          to: { kind: "role", role_id: "01a254bc-f780-7001-8001-0000000000c1" },
          notice: { event: "strictness_changed" },
        },
      },
    } as unknown as ServerFrame);
    flush();
    await tick();
    expect(steps()).toBe(2);
    expect(revision()).toBe(1);

    await connect(null);
    await connect(new FakeCore());
    expect(revision()).toBe(2);
  });

  // Event: the project's page stands open, and an account is removed on the
  // phone. The event comes on the window's own subscription.
  test("the steps are read again when the project's accounts change, the merge rules are not (ADE-740)", async () => {
    const core = new FakeCore();
    const { source } = await follow(core);
    const steps = () => source.strictness?.revision(projectId);
    const say = async (name: string, data: object) => {
      core.harness.frame({
        t: "evt",
        sub: 3,
        ev: 900,
        name,
        data,
      } as unknown as ServerFrame);
      flush();
      await tick();
    };
    expect(steps()).toBe(0);
    await say("account.removed", { account_id: "a1" });
    expect(steps()).toBe(1);
    await say("account.added", { account: { id: "a2" } });
    expect(steps()).toBe(2);
    // Antigravity has the second maker while its limits name the group. The
    // first event of an account counts, since nobody knows what it had.
    for (const [group, revision] of [
      ["Gemini Models", 3],
      ["Gemini Models", 3],
      ["Claude and GPT models", 4],
      ["Claude and GPT models", 4],
      ["Gemini Models", 5],
      ["Gemini Models", 5],
    ] as const) {
      const limits = { windows: [{ name: `${group}.weekly` }] };
      await say("account.updated", {
        account: { id: "a3", client: "antigravity", limits },
      });
      expect(steps()).toBe(revision);
    }
    const allows = (project_id: string) =>
      say("account.project.updated", { settings: { project_id } });
    await allows("01a254bc-f780-7001-8001-0000000000a2");
    expect(steps()).toBe(5);
    await allows(projectId);
    expect(steps()).toBe(6);
    expect(source.policyRevision?.(projectId)).toBe(0);
  });

  // Event: the waiting list of all projects shows a card whose yes depends on
  // the project's makers, and nobody has opened that project in this window,
  // so its tasks are not followed. An account is removed on the phone. Later
  // the person opens the project's page as well.
  test("the steps of a project that is only read are read again when its accounts change, once (ADE-1130)", async () => {
    const core = new FakeCore();
    const [current, setCurrent] = createSignal<CoreClient | undefined>(
      undefined,
    );
    const source = createCoreTeamSource({
      currentClient: current,
    } as unknown as CoreSource);
    setCurrent(await core.harness.connect(welcome));
    flush();
    await tick();
    const steps = () => source.strictness?.revision(projectId) ?? Number.NaN;
    const say = async (name: string, data: object) => {
      core.harness.frame({
        t: "evt",
        sub: 3,
        ev: 900,
        name,
        data,
      } as unknown as ServerFrame);
      flush();
      await tick();
    };

    // The row of the card reads the steps, and nothing follows the project's
    // tasks.
    const read = steps();
    const row = createRoot((dispose) => {
      void source.strictness?.read(projectId);
      return dispose;
    });
    await tick();
    expect(core.sent("events.subscribe")).toEqual([]);
    expect(steps()).toBe(read);
    await say("account.removed", { account_id: "a1" });
    expect(steps()).toBe(read + 1);

    // The card is answered and its row goes. What listens for the project
    // does not go with the row that read first.
    row();
    flush();
    await say("account.added", { account: { id: "a2" } });
    expect(steps()).toBe(read + 2);

    // Followed as well, one event is still one change.
    const link = source.link?.(projectId);
    if (!link) throw new Error("the core-backed source has no link");
    stops.push(link.watch(() => undefined));
    flush();
    await tick();
    expect(core.sent("events.subscribe")).toHaveLength(1);
    const followed = steps();
    await say("account.removed", { account_id: "a3" });
    expect(steps()).toBe(followed + 1);
    // Another project's accounts are not this one's.
    await say("account.project.updated", {
      settings: { project_id: "01a254bc-f780-7001-8001-0000000000a2" },
    });
    expect(steps()).toBe(followed + 1);
  });

  // Event: the person reads a child task in the window and answers on the
  // phone the PM's card that makes its parent Fast. No `task.updated` comes
  // for the child, and its page still shows two rounds of review and the old
  // merge conditions. Another child stands in a tab behind.
  test("a shown task that counts by another's step is read again when a step changes, and one out of sight when it is shown (ADE-1130)", async () => {
    const values = {
      usual: {
        tests: "own_change",
        review: "session",
        rounds: 2,
        care: "ask",
        ci: "project",
      },
      fast: {
        tests: "none",
        review: "session",
        rounds: 1,
        care: "look",
        ci: "skip",
      },
    } as const;
    const by = { kind: "owner" } as const;
    /** The core's tables while the parent is at `step`: both children count by it. */
    const fill = (core: FakeCore, body: string, step: "usual" | "fast") => {
      const own = {
        step,
        source: "task",
        values: values[step],
        by,
        at,
      } as const;
      const fromParent = { ...own, source: "parent" } as const;
      const parent = summary("t1", "ALPHA-1", { strictness: own });
      const child = summary("t2", "ALPHA-2", {
        parent_id: "t1",
        head: "b2",
        strictness: fromParent,
      });
      const behind = summary("t3", "ALPHA-3", {
        parent_id: "t1",
        head: "c3",
        strictness: fromParent,
      });
      // Set to Fast itself, and merged into a branch that waits for its checks.
      const fixed = summary("t4", "ALPHA-4", {
        head: "d4",
        strictness: {
          step: "fast",
          source: "task",
          values: values.fast,
          by,
          at,
        },
        destination_checks: { mode: "all" },
      });
      core.tasks = [parent, child, behind, fixed];
      core.details.set("t4", detail(fixed, { body }));
      core.details.set("t1", detail(parent));
      core.details.set("t2", detail(child, { body }));
      core.details.set("t3", detail(behind, { body }));
    };
    const core = new FakeCore();
    fill(core, "before the change", "usual");
    const { link, changes, connect } = await follow(core);
    /** The step the page has for the task, and where it comes from. */
    const counts = (key: string) => last(changes, key)?.strictness?.counts;
    /** A page says that it shows the task; a source without the word says nothing. */
    const show = (key: string) =>
      (link as typeof link & { show?: (key: string) => () => void }).show?.(
        key,
      ) ?? (() => undefined);
    const checks = (of: FakeCore, id: string) =>
      of
        .sent("merge.check")
        .filter((request) =>
          (request.args as { task_ids: string[] }).task_ids.includes(id),
        ).length;
    const stepChanged = async (of: FakeCore) => {
      of.harness.frame({
        t: "evt",
        sub: 7,
        ev: 900,
        name: "strictness.updated",
        data: { project_id: projectId },
      } as unknown as ServerFrame);
      flush();
      await settle();
    };
    const bodies = () =>
      changes
        .filter(
          (change): change is Extract<TeamChange, { kind: "task" }> =>
            change.kind === "task" && change.task.id === "ALPHA-2",
        )
        .map((change) => change.task.request?.body);

    // The other child was read, and its tab went behind.
    link.open("ALPHA-3");
    show("ALPHA-3")();
    // A task with a step of its own stands in a view beside.
    link.open("ALPHA-4");
    const beside = show("ALPHA-4");
    await settle();
    const own = { read: core.reads("t4"), checked: checks(core, "t4") };
    expect(own).toEqual({ read: 1, checked: 1 });
    // The child is on the screen, in two views, and its first read is still
    // out: the task came, its merge check has not.
    core.holding.add("merge.check");
    link.open("ALPHA-2");
    const view = show("ALPHA-2");
    const other = show("ALPHA-2");
    await settle();
    expect(core.held.map((request) => request.op)).toEqual(["merge.check"]);
    const read = { t2: core.reads("t2"), t3: core.reads("t3") };
    const checked = { t2: checks(core, "t2"), t3: checks(core, "t3") };
    expect(read).toEqual({ t2: 1, t3: 1 });
    expect(checked).toEqual({ t2: 1, t3: 1 });

    expect(counts("ALPHA-2")).toEqual({ step: "usual", source: "parent" });

    // The parent goes to Fast, and the core answers so from now on.
    fill(core, "after the change", "fast");
    await stepChanged(core);
    core.holding.delete("merge.check");
    core.answerHeld("merge.check");
    await settle();
    // The shown child: one task and one merge check more, for two views.
    expect(core.reads("t2")).toBe(read.t2 + 1);
    expect(checks(core, "t2")).toBe(checked.t2 + 1);
    // What was asked before the change never came onto the page.
    expect(bodies()).not.toContain("before the change");
    expect(bodies().at(-1)).toBe("after the change");
    // The page has the child at the step its parent has now.
    expect(counts("ALPHA-2")).toEqual({ step: "fast", source: "parent" });
    // A step of the branch may have changed as well. The task with its own
    // Fast takes the checks of that branch and no `task.updated` comes for
    // it: one read, as for the child.
    expect(core.reads("t4")).toBe(own.read + 1);
    expect(checks(core, "t4")).toBe(own.checked + 1);
    expect(counts("ALPHA-4")).toEqual({ step: "fast", source: "task" });
    beside();
    // The one behind was not asked, and still has the step it was read with.
    expect(core.reads("t3")).toBe(read.t3);
    expect(checks(core, "t3")).toBe(checked.t3);
    expect(counts("ALPHA-3")).toEqual({ step: "usual", source: "parent" });

    // Its tab comes forward: read once. Behind and forward again: nothing.
    const forward = show("ALPHA-3");
    await settle();
    expect(core.reads("t3")).toBe(read.t3 + 1);
    expect(checks(core, "t3")).toBe(checked.t3 + 1);
    expect(counts("ALPHA-3")).toEqual({ step: "fast", source: "parent" });
    forward();
    const again = show("ALPHA-3");
    await settle();
    expect(core.reads("t3")).toBe(read.t3 + 1);
    expect(checks(core, "t3")).toBe(checked.t3 + 1);

    // One of the two views closes. The next change is still one read.
    view();
    await stepChanged(core);
    expect(core.reads("t2")).toBe(read.t2 + 2);
    expect(checks(core, "t2")).toBe(checked.t2 + 2);
    expect(core.reads("t3")).toBe(read.t3 + 2);

    // The connection drops and comes back: both are shown as before.
    const next = new FakeCore();
    fill(next, "after the change", "fast");
    await connect(null);
    await connect(next);
    await settle();
    expect({ t2: next.reads("t2"), t3: next.reads("t3") }).toEqual({
      t2: 1,
      t3: 1,
    });
    await stepChanged(next);
    expect({ t2: next.reads("t2"), t3: next.reads("t3") }).toEqual({
      t2: 2,
      t3: 2,
    });
    other();
    again();
  });

  // Event: the person reads a task with a head in the window and sets it to
  // Fast on the phone, or says yes there to the PM's card for it. The core
  // writes one journal row and sends `task.updated` with it, then
  // `strictness.updated`.
  describe("a task's own step, changed elsewhere (ADE-1130)", () => {
    const by = { kind: "owner" } as const;
    const values = {
      usual: {
        tests: "own_change",
        review: "session",
        rounds: 2,
        care: "ask",
        ci: "project",
      },
      fast: {
        tests: "none",
        review: "session",
        rounds: 1,
        care: "look",
        ci: "skip",
      },
    } as const;
    const own = (step: "usual" | "fast") =>
      ({ step, source: "task", values: values[step], by, at }) as const;
    /** The core's tables while the lower task is at `step`. */
    const fill = (core: FakeCore, body: string, step: "usual" | "fast") => {
      const lower = summary("t1", "ALPHA-1", {
        head: "a1",
        strictness: own(step),
      });
      const upper = summary("t2", "ALPHA-2", { head: "b2", stacked_on: "t1" });
      core.tasks = [lower, upper];
      core.details.set("t1", detail(lower, { body }));
      core.details.set("t2", detail(upper, { body }));
      return lower;
    };
    /** The row of the change as the core publishes it, with the task as it is now. */
    const updated = (
      core: FakeCore,
      task: Common_TaskSummary,
      fields: string[],
    ) =>
      core.updated(task, {
        n: 1,
        task_id: task.id,
        project_id: projectId,
        kind: "updated",
        by,
        at,
        data: { fields },
      });
    const stepsChanged = (core: FakeCore) =>
      core.harness.frame({
        t: "evt",
        sub: 7,
        ev: 900,
        name: "strictness.updated",
        data: { project_id: projectId },
      } as unknown as ServerFrame);
    /** The merge checks asked for exactly this stack. */
    const checks = (core: FakeCore, ...stack: string[]) =>
      core
        .sent("merge.check")
        .filter(
          (request) =>
            (request.args as { task_ids: string[] }).task_ids.join() ===
            stack.join(),
        ).length;
    const body = (changes: TeamChange[], key: string) =>
      changes
        .filter(
          (change): change is Extract<TeamChange, { kind: "task" }> =>
            change.kind === "task" &&
            change.task.id === key &&
            change.task.request !== undefined,
        )
        .at(-1)?.task.request?.body;
    /** The tasks of `keys` open on a page, read and at rest. */
    const shown = async (core: FakeCore, ...keys: string[]) => {
      fill(core, "before the change", "usual");
      const followed = await follow(core);
      const { link } = followed;
      for (const key of keys) {
        link.open(key);
        stops.push(
          (link as typeof link & { show?: (key: string) => () => void }).show?.(
            key,
          ) ?? (() => undefined),
        );
      }
      await settle();
      return followed;
    };

    test("a shown task at rest is read once for the two events of its own step (ADE-1130)", async () => {
      const core = new FakeCore();
      const { changes } = await shown(core, "ALPHA-1");
      const before = { read: core.reads("t1"), checked: checks(core, "t1") };
      expect(before).toEqual({ read: 1, checked: 1 });

      updated(core, fill(core, "after the change", "fast"), ["strictness"]);
      stepsChanged(core);
      flush();
      await settle();
      expect(core.reads("t1")).toBe(before.read + 1);
      expect(checks(core, "t1")).toBe(before.checked + 1);
      expect(last(changes, "ALPHA-1")?.strictness?.counts).toEqual({
        step: "fast",
        source: "task",
      });
      expect(body(changes, "ALPHA-1")).toBe("after the change");
    });

    test("a shown task above it in the stack is read once for the two events as well (ADE-1130)", async () => {
      const core = new FakeCore();
      const { changes } = await shown(core, "ALPHA-1", "ALPHA-2");
      const before = {
        lower: core.reads("t1"),
        upper: core.reads("t2"),
        lowerChecked: checks(core, "t1"),
        upperChecked: checks(core, "t1", "t2"),
      };
      expect(before).toEqual({
        lower: 1,
        upper: 1,
        lowerChecked: 1,
        upperChecked: 1,
      });

      updated(core, fill(core, "after the change", "fast"), ["strictness"]);
      stepsChanged(core);
      flush();
      await settle();
      expect({
        lower: core.reads("t1"),
        upper: core.reads("t2"),
        lowerChecked: checks(core, "t1"),
        upperChecked: checks(core, "t1", "t2"),
      }).toEqual({ lower: 2, upper: 2, lowerChecked: 2, upperChecked: 2 });
      expect(last(changes, "ALPHA-1")?.strictness?.counts).toEqual({
        step: "fast",
        source: "task",
      });
      expect(body(changes, "ALPHA-1")).toBe("after the change");
      expect(body(changes, "ALPHA-2")).toBe("after the change");
    });

    test("a row that names another field beside the step is read at task.updated (ADE-1130)", async () => {
      const core = new FakeCore();
      await shown(core, "ALPHA-1", "ALPHA-2");
      const before = {
        lower: core.reads("t1"),
        upper: core.reads("t2"),
        lowerChecked: checks(core, "t1"),
        upperChecked: checks(core, "t1", "t2"),
      };

      // No `strictness.updated` is sent here: the read is this event's own.
      updated(core, fill(core, "after the change", "fast"), [
        "strictness",
        "title",
      ]);
      flush();
      await tick();
      expect({ lower: core.reads("t1"), upper: core.reads("t2") }).toEqual({
        lower: before.lower + 1,
        upper: before.upper + 1,
      });
      await settle();
      expect({
        lower: core.reads("t1"),
        upper: core.reads("t2"),
        lowerChecked: checks(core, "t1"),
        upperChecked: checks(core, "t1", "t2"),
      }).toEqual({
        lower: before.lower + 1,
        upper: before.upper + 1,
        lowerChecked: before.lowerChecked + 1,
        upperChecked: before.upperChecked + 1,
      });
    });

    // Event: the page shows a finished task whose parent, the task it was
    // stacked on, is still open, and the parent goes to Fast on the phone.
    test("a shown closed task above it is read once, at task.updated, and asks no merge check (ADE-1130)", async () => {
      const core = new FakeCore();
      /** The tables with the closed task, which counts by the lower one's step. */
      const fillClosed = (body: string, step: "usual" | "fast") => {
        const lower = fill(core, body, step);
        const closed = summary("t3", "ALPHA-3", {
          state: "closed",
          parent_id: "t1",
          stacked_on: "t1",
          head: "c3",
          strictness: { ...own(step), source: "parent" },
        });
        core.tasks.push(closed);
        core.details.set("t3", detail(closed, { body }));
        return lower;
      };
      const checked = () =>
        core
          .sent("merge.check")
          .filter((request) =>
            (request.args as { task_ids: string[] }).task_ids.includes("t3"),
          ).length;
      fillClosed("before the change", "usual");
      const { link, changes } = await follow(core);
      link.open("ALPHA-3");
      stops.push(
        (link as typeof link & { show?: (key: string) => () => void }).show?.(
          "ALPHA-3",
        ) ?? (() => undefined),
      );
      await settle();
      const read = core.reads("t3");
      expect(read).toBe(1);
      expect(last(changes, "ALPHA-3")?.strictness?.counts).toEqual({
        step: "usual",
        source: "parent",
      });

      updated(core, fillClosed("after the change", "fast"), ["strictness"]);
      stepsChanged(core);
      flush();
      await settle();
      expect(core.reads("t3")).toBe(read + 1);
      expect(last(changes, "ALPHA-3")?.strictness?.counts).toEqual({
        step: "fast",
        source: "parent",
      });
      expect(body(changes, "ALPHA-3")).toBe("after the change");
      expect(checked()).toBe(0);
    });
  });

  test("a question about a task created while away keeps its task (B4, round 2)", async () => {
    const first = new FakeCore();
    first.tasks = [summary("t1", "ALPHA-1")];
    const { changes, connect } = await follow(first);
    await connect(null);

    // The PM created ALPHA-2 and asked the owner about it meanwhile.
    const second = new FakeCore();
    second.tasks = [summary("t1", "ALPHA-1"), summary("t2", "ALPHA-2")];
    second.questions = [mail("q1", "t2")];
    await connect(second);

    const questions = lastOf(changes, "questions")?.questions;
    expect(questions?.map((item) => [item.id, item.taskId])).toEqual([
      ["q1", "ALPHA-2"],
    ]);
  });

  test("a question answered while a reconnect reads does not come back with the older list (ADE-1024)", async () => {
    const first = new FakeCore();
    first.tasks = [summary("t1", "ALPHA-1")];
    const { changes, connect } = await follow(first);
    await connect(null);

    const second = new FakeCore();
    const asked = mail("q1", "t1");
    second.tasks = first.tasks;
    second.questions = [asked];
    // The questions of the reconnect are answered at once and shown after the list of tasks.
    second.holding.add("task.list");
    await connect(second);
    second.questions = [];
    second.mailUpdated(asked);
    await tick();
    second.answerHeld("task.list");
    await tick();
    expect(lastOf(changes, "ready")?.ready).toBe(true);
    const shown = lastOf(changes, "questions")?.questions;
    expect(shown, "the answered question is back").toEqual([]);
  });

  test("a stream of messages has the questions read one at a time (ADE-1024)", async () => {
    const core = new FakeCore();
    core.tasks = [summary("t1", "ALPHA-1")];
    const { changes } = await follow(core);
    const before = core.sent("mail.list").length;
    core.holding.add("mail.list");
    for (let event = 1; event <= 100; event += 1) {
      core.questions = [mail(`q${event}`, "t1")];
      core.mailUpdated(mail(`q${event}`, "t1"));
    }
    await tick();
    while (core.held.length) {
      core.answerHeld("mail.list");
      await tick();
    }
    const shown = lastOf(changes, "questions")?.questions;
    expect(shown?.map((item) => item.id)).toEqual(["q100"]);
    expect(core.sent("mail.list").length - before).toBe(2);
  });

  test("a question that went up comes and goes with its own message and with its task (ADE-523)", async () => {
    const core = new FakeCore();
    const task = summary("t1", "ALPHA-1");
    core.tasks = [task];
    const { changes } = await follow(core);
    const asked = mail("q1", "t1", {
      from: { kind: "cli", session: "night" },
      to: { kind: "role", role_id: "lead" },
    });
    const raised: Common_TaskMail = {
      ...asked,
      raised: { to: "owner", at: "2026-12-13T00:30:00.000Z", pm: "pm" },
    };
    const shown = () =>
      lastOf(changes, "questions")?.questions.map((item) => item.id);

    // Between two roles it is none of the owner's.
    const reads = core.sent("mail.list").length;
    core.mailUpdated(asked);
    await tick();
    expect(core.sent("mail.list")).toHaveLength(reads);

    core.questions = [raised];
    core.mailUpdated(raised);
    await expect.poll(shown).toEqual(["q1"]);
    expect(lastOf(changes, "questions")?.questions[0]).toMatchObject({
      taskId: "ALPHA-1",
      from: "cli:night",
      unansweredBy: { asked: "lead", pm: "pm", sentAt: asked.sent_at },
    });

    // The work ends: no message says that the question is over.
    core.questions = [];
    core.updated(task);
    await expect.poll(shown).toEqual([]);
  });

  test("a question is there as the core gave it, from the list and from a thread, also once it closed (ADE-523)", async () => {
    const core = new FakeCore();
    const task = summary("t1", "ALPHA-1");
    core.tasks = [task];
    core.details.set("t1", detail(task));
    core.questions = [mail("q1", "t1")];
    core.thread = [mail("q2", "t1")];
    const { link, changes } = await follow(core);
    await expect.poll(() => link.question("q1")).toEqual(mail("q1", "t1"));
    expect(link.question("q2")).toBeUndefined();

    link.open("ALPHA-1");
    await expect.poll(() => link.question("q2")).toEqual(mail("q2", "t1"));

    core.questions = [];
    core.mailUpdated(
      mail("a1", "t1", {
        from: { kind: "owner" },
        to: { kind: "role", role_id: "pm" },
        kind: "answer",
        reply_to: "q1",
      }),
    );
    await expect
      .poll(() => lastOf(changes, "questions")?.questions)
      .toEqual([]);
    expect(link.question("q1")).toEqual(mail("q1", "t1"));
  });

  test("a thread reaches a found message past mail.list's page (review B6)", async () => {
    const core = new FakeCore();
    const task = summary("t1", "ALPHA-1");
    core.tasks = [task];
    core.details.set("t1", detail(task));
    // Ids grow with time, as uuid7 ones do.
    const id = (n: number) => `m${String(n).padStart(5, "0")}`;
    core.thread = Array.from({ length: 6_000 }, (_, n) =>
      mail(id(n), "t1", { kind: "note", to: { kind: "role", role_id: "w1" } }),
    );
    const { link, changes } = await follow(core);
    const pages = () =>
      core
        .sent("mail.list")
        .filter((request) => (request.args as { task_id?: string }).task_id)
        .length;
    const shown = () =>
      new Set(last(changes, "ALPHA-1")?.messages.map((item) => item.id));

    // The search found the 3,000th newest message: within its 5,000.
    link.open("ALPHA-1", id(3_000));
    await settle();
    expect(shown().has(id(3_000))).toBe(true);
    expect(shown().size).toBe(3_000);
    expect(pages()).toBe(30);

    // Older than any the search reads: the thread stops at 5,000.
    link.open("ALPHA-1", id(0));
    await settle();
    expect(shown().size).toBe(5_000);
    expect(pages()).toBe(30 + 50);
  });

  test("a task older than the board's window is read by its key (review B19)", async () => {
    const core = new FakeCore();
    const board = summary("t1", "ALPHA-1");
    const old = summary("t9", "ALPHA-9", { state: "closed" });
    core.tasks = [board];
    core.details.set("t1", detail(board));
    core.details.set("t9", detail(old));
    core.thread = [mail("m1", "t9", { kind: "note" })];
    const { link, changes } = await follow(core);
    expect(last(changes, "ALPHA-9")).toBeUndefined();

    expect(await link.find("ALPHA-9")).toBe(true);
    expect(last(changes, "ALPHA-9")?.title).toBe("ALPHA-9");
    // Then it opens as a task on the board does, with its found message.
    link.open("ALPHA-9", "m1");
    await settle();
    const opened = last(changes, "ALPHA-9");
    expect(opened?.partial).toBeFalsy();
    expect(opened?.messages.map((item) => item.id)).toEqual(["m1"]);

    // A task the core does not have stays missing; one on the board is there.
    expect(await link.find("ALPHA-404")).toBe(false);
    const asked = core.sent("task.get").length;
    expect(await link.find("ALPHA-1")).toBe(true);
    expect(core.sent("task.get")).toHaveLength(asked);
  });

  test("a by-key read the connection drops goes on over the next one (review B21)", async () => {
    const old = summary("t9", "ALPHA-9", { state: "closed" });
    const first = new FakeCore();
    first.tasks = [summary("t1", "ALPHA-1")];
    first.details.set("t9", detail(old));
    const { link, changes, connect } = await follow(first);

    first.holding.add("task.get");
    let answer: boolean | "refused" | undefined;
    const asked = link.find("ALPHA-9").then(
      (found) => (answer = found),
      () => (answer = "refused"),
    );
    await tick();
    expect(first.held).toHaveLength(1);
    first.harness.disconnect();
    await tick();
    // Neither missing nor failed: the read waits for the next connection.
    expect(answer).toBeUndefined();

    const second = new FakeCore();
    second.tasks = [summary("t1", "ALPHA-1")];
    second.details.set("t9", detail(old));
    await connect(second);
    await asked;
    expect(answer).toBe(true);
    expect(last(changes, "ALPHA-9")?.title).toBe("ALPHA-9");
    expect(second.sent("task.get").map((request) => request.args)).toEqual([
      { task: { project_id: projectId, key: "ALPHA-9" } },
    ]);
  });

  test("a by-key read waits for a place on a full live connection (review B21)", async () => {
    const core = new FakeCore();
    core.tasks = [summary("t1", "ALPHA-1")];
    core.details.set("t9", detail(summary("t9", "ALPHA-9")));
    const { link, changes } = await follow(core);

    // Reads of other projects' teams fill the client's in-flight limit.
    core.holding.add("task.get");
    const queued = Array.from(
      { length: welcome.limits.max_inflight },
      (_, index) => link.find(`BETA-${String(index + 1)}`).catch(() => false),
    );
    await tick();
    expect(core.held).toHaveLength(welcome.limits.max_inflight);
    const asked = link.find("ALPHA-9");
    const byKey = () =>
      core
        .sent("task.get")
        .filter(
          ({ args }) =>
            JSON.stringify(args) ===
            JSON.stringify({ task: { project_id: projectId, key: "ALPHA-9" } }),
        );
    await tick();
    expect(byKey()).toHaveLength(0);
    core.holding.delete("task.get");
    core.answerHeld("task.get");
    await Promise.all(queued);
    expect(await asked).toBe(true);
    expect(byKey()).toHaveLength(1);
    expect(last(changes, "ALPHA-9")?.title).toBe("ALPHA-9");
  });

  test("only the core's not_found makes a found task missing (review B21)", async () => {
    const core = new FakeCore();
    core.tasks = [summary("t1", "ALPHA-1")];
    const { link } = await follow(core);
    expect(await link.find("ALPHA-404")).toBe(false);

    // Any other refusal on a live connection is a failed read, for the
    // view to offer again.
    core.holding.add("task.get");
    const refused = link.find("ALPHA-9");
    await tick();
    const [request] = core.held.splice(0);
    if (!request) throw new Error("no task.get asked");
    core.harness.refuse(request, {
      code: "internal",
      message: "The operation could not be completed",
      retryable: false,
      admitted: false,
      details: { incident: "01a254bc-f780-7001-8001-0000000000e1" },
    });
    await expect(refused).rejects.toBeInstanceOf(CoreError);
  });
});
