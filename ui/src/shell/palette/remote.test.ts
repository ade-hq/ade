// ADE-281 card B: the palette asks the core for tasks and mail once the owner
// stops typing, keeps only the latest answer, and says why there is none.
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { CoreNotReady } from "../../data/core-source";
import type { CoreActions } from "../../data/projects-source";
import { CoreError } from "../../ipc/client";
import type {
  Search_hit,
  Search_query_args,
  Search_query_result,
} from "../../ipc/wire.generated";
import { createRemoteSearch, searchDelay, searchLimit } from "./remote";

/** Timers the test runs by hand: `pass(ms)` fires what is due. */
function manualTimers() {
  let now = 0;
  let next = 1;
  const due = new Map<number, { at: number; run: () => void }>();
  return {
    set(run: () => void, ms: number) {
      const id = next++;
      due.set(id, { at: now + ms, run });
      return id;
    },
    clear(id: number) {
      due.delete(id);
    },
    pass(ms: number) {
      now += ms;
      for (const [id, timer] of due)
        if (timer.at <= now) {
          due.delete(id);
          timer.run();
        }
    },
  };
}

/** A core whose answers the test settles in any order. */
function fakeCore() {
  const asked: {
    args: Search_query_args;
    answer: (result: Search_query_result) => void;
    fail: (error: unknown) => void;
  }[] = [];
  const core: Pick<CoreActions, "search"> = {
    search: (args) =>
      new Promise((answer, fail) => asked.push({ args, answer, fail })),
  };
  return { core, asked };
}

const hit = (fields: Partial<Search_hit> & Pick<Search_hit, "id">) =>
  ({
    kind: "task",
    project_id: "lotos",
    title: "Перенести настройки",
    detail: "ЛОТ-41",
    state: "open",
    task_id: null,
    task_key: null,
    role_id: null,
    matched: "key",
    at: "2026-12-17T01:00:00.000Z",
    ...fields,
  }) satisfies Search_hit;

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

/** What the palette reads now, once Solid has applied the writes. */
function now(search: ReturnType<typeof createRemoteSearch>) {
  flush();
  return search.found();
}

describe("the palette's search in the core", () => {
  it("asks once, after the owner stops typing, for tasks and mail", async () => {
    const timers = manualTimers();
    const { core, asked } = fakeCore();
    const search = createRemoteSearch(() => core, timers);
    search.ask("л");
    expect(now(search).status).toBe("idle");
    search.ask("ло");
    timers.pass(searchDelay - 1);
    search.ask(" лот ");
    expect(now(search)).toEqual({
      query: "лот",
      status: "waiting",
      items: [],
    });
    timers.pass(searchDelay - 1);
    expect(asked).toHaveLength(0);
    timers.pass(1);
    await settle();
    expect(asked.map((each) => each.args)).toEqual([
      { text: "лот", kinds: ["role", "task", "mail"], limit: searchLimit },
    ]);
  });

  it("keeps the latest query's answer and drops an older one", async () => {
    const timers = manualTimers();
    const { core, asked } = fakeCore();
    const search = createRemoteSearch(() => core, timers);
    search.ask("лот");
    timers.pass(searchDelay);
    await settle();
    search.ask("лот-41");
    timers.pass(searchDelay);
    await settle();
    expect(asked).toHaveLength(2);
    asked[1]?.answer({
      hits: [
        hit({ id: "t41" }),
        hit({
          id: "m1",
          kind: "mail",
          title: "Готово к ревью",
          detail: "Лид",
          state: "note",
          task_id: "t41",
          task_key: "ЛОТ-41",
          role_id: "lead",
          matched: "body",
        }),
        hit({ id: "lotos", kind: "project", title: "Лотос" }),
        hit({
          id: "lead",
          kind: "role",
          title: "Лид",
          detail: "lead",
          state: "never_started",
        }),
      ],
      truncated: ["mail"],
      skipped: [],
    });
    await settle();
    asked[0]?.answer({ hits: [hit({ id: "t7" })], truncated: [], skipped: [] });
    await settle();
    expect(now(search)).toEqual({
      query: "лот-41",
      status: "ready",
      items: [
        {
          kind: "task",
          projectId: "lotos",
          id: "t41",
          title: "Перенести настройки",
          detail: "ЛОТ-41",
          state: "open",
          taskId: null,
          taskKey: "ЛОТ-41",
          roleId: null,
        },
        {
          kind: "mail",
          projectId: "lotos",
          id: "m1",
          title: "Готово к ревью",
          detail: "Лид",
          state: "note",
          taskId: "t41",
          taskKey: "ЛОТ-41",
          roleId: "lead",
        },
        {
          kind: "role",
          projectId: "lotos",
          id: "lead",
          title: "Лид",
          detail: "lead",
          state: "never_started",
          taskId: null,
          taskKey: null,
          roleId: null,
        },
      ],
      more: true,
    });
  });

  it("says why it has no answer", async () => {
    const cases: [string, (asked: ReturnType<typeof fakeCore>) => void][] = [
      [
        "offline",
        ({ asked }) => asked[0]?.fail(new CoreNotReady("disconnected")),
      ],
      [
        "unsupported",
        ({ asked }) =>
          asked[0]?.fail(
            new CoreError({
              code: "unknown_op",
              message: "unknown operation",
              retryable: false,
              admitted: false,
              details: {},
            }),
          ),
      ],
      [
        "unsupported",
        ({ asked }) =>
          asked[0]?.answer({
            hits: [],
            truncated: [],
            skipped: [
              { kind: "task", reason: "feature" },
              { kind: "mail", reason: "feature" },
            ],
          }),
      ],
      ["failed", ({ asked }) => asked[0]?.fail(new Error("closed"))],
    ];
    for (const [status, settleWith] of cases) {
      const timers = manualTimers();
      const fake = fakeCore();
      const search = createRemoteSearch(() => fake.core, timers);
      search.ask("лот");
      timers.pass(searchDelay);
      await settle();
      settleWith(fake);
      await settle();
      expect(now(search), status).toEqual({
        query: "лот",
        status,
        items: [],
      });
    }
  });

  it("is off without a core", () => {
    const timers = manualTimers();
    const search = createRemoteSearch(() => undefined, timers);
    expect(now(search).status).toBe("off");
    search.ask("лот");
    timers.pass(searchDelay);
    expect(now(search)).toEqual({ query: "лот", status: "off", items: [] });
  });
});
