import { createSignal, flush } from "solid-js";
import { afterEach, describe, expect, test } from "vitest";
import { CoreNotReady, type CoreSource } from "../data/core-source";
import type { CoreClient } from "../ipc/client";
import { CoreHarness, type Request } from "../ipc/fake/harness";
import { fixtureWelcome } from "../ipc/fake/core";
import type {
  Common_TaskDetail,
  Common_TaskEvent,
  Common_TaskSummary,
} from "../ipc/wire.generated";
import type { ServerFrame } from "../ipc/wire";
import { createCoreTeamSource } from "./core-team-source";
import type { Task, TeamChange } from "./team-source";

// ADE-171 review B1, B5, B6: the core-backed team on a fake core. A read
// that started before a newer change never replaces it; a note is not sent
// on a later connection; a stack's lower task re-reads the open upper one;
// a change of status alone re-reads the holder's stop.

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

/** A core that answers each read from its tables and can hold `task.get`. */
class FakeCore {
  readonly harness = new CoreHarness();
  readonly held: Request[] = [];
  tasks: Common_TaskSummary[] = [];
  readonly details = new Map<string, Common_TaskDetail>();
  holdReads = false;
  private ev = 1;

  constructor() {
    this.harness.onRequest = (request) => {
      if (request.op === "task.get" && this.holdReads) {
        this.held.push(request);
        return;
      }
      this.harness.reply(request, this.answer(request));
    };
  }

  answer(request: Request): object {
    switch (request.op) {
      case "events.subscribe":
        return { sub: 7 };
      case "task.list":
        return { tasks: this.tasks, next: null };
      case "mail.list":
        return { messages: [] };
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
    const { task } = request.args as { task: { task_id: string } };
    return this.details.get(task.task_id);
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
async function follow(core: FakeCore) {
  const [current, setCurrent] = createSignal<CoreClient | undefined>(undefined);
  const source = createCoreTeamSource({
    currentClient: current,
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
  return { link, changes, connect };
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
});
