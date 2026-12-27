// A page that reads again at each event of the core: one read at a time, and the last state arrives.
import { createRoot, createSignal, flush } from "solid-js";
import { expect, test } from "vitest";
import { createProjectRun } from "./ProjectRun";
import type { CoreActions } from "../data/projects-source";
import type { CoreClient } from "../ipc/client";
import { createReadPacer } from "../usage/refresh";

const turn = () => new Promise<void>((done) => setTimeout(done, 0));

test("a stream of events during a read gives one more read, and the last state is shown", async () => {
  let state = 0;
  let shown = -1;
  const answers: (() => void)[] = [];
  const reads = createReadPacer(0, async () => {
    const read = state;
    await new Promise<void>((done) => answers.push(done));
    shown = read;
  });
  void reads.poke(true);
  let last = Promise.resolve();
  for (let event = 0; event < 200; event += 1) {
    state += 1;
    last = reads.poke(true);
  }
  await turn();
  expect(answers, "one read at a time").toHaveLength(1);
  answers.shift()?.();
  await turn();
  expect(answers, "one read more for the whole stream").toHaveLength(1);
  answers.shift()?.();
  await last;
  expect(shown, "the last state has arrived").toBe(200);
  await turn();
  expect(answers, "the reading ends with the stream").toHaveLength(0);
});

test("an event after a refused read is read too", async () => {
  let asked = 0;
  const reads = createReadPacer(0, async () => {
    asked += 1;
    await turn();
    if (asked === 1) throw new Error("refused");
  });
  const first = reads.poke(true);
  await reads.poke(true);
  await first;
  expect(asked).toBe(2);
});

const projectId = "01a254bc-f780-7001-8001-0000000000a1";

/** A connection whose `project.run.show` waits for the case, and that takes 64 requests at once. */
function connection(state: () => string) {
  const listeners = new Set<(event: object) => void>();
  const waiting: { end(): void; cut(): void }[] = [];
  let asked = 0;
  const client = {
    welcome: { features: ["project_run"] },
    onEvent(listener: (event: object) => void) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    request() {
      asked += 1;
      if (waiting.length >= 64)
        return Promise.reject(new Error("Core request limit reached"));
      const run = {
        binding: null,
        run: { id: state(), state: "active", terminal_id: "t1" },
      };
      return new Promise((end, cut) =>
        waiting.push({
          end: () => end(run),
          cut: () => cut(new Error("The connection is closed")),
        }),
      );
    },
  } as unknown as CoreClient;
  return {
    client,
    waiting,
    asked: () => asked,
    tell: () => {
      for (const listener of listeners)
        listener({
          ev: 1,
          name: "project.updated",
          data: { project: { id: projectId } },
        });
    },
  };
}

function page(first: CoreClient) {
  return createRoot((dispose) => {
    const [client, setClient] = createSignal<CoreClient | undefined>(first);
    const core = {
      terminalClient: client,
      connection: () => ({ state: "live" }),
      phase: () => null,
    } as unknown as CoreActions;
    const run = createProjectRun(
      core,
      projectId,
      () => true,
      () => undefined,
      () => false,
    );
    return { run, setClient, dispose };
  });
}

const settle = async () => {
  flush();
  await turn();
  flush();
};

test("the page of a project's run takes the last state after more events than the core takes requests", async () => {
  let state = "run-0";
  const core = connection(() => state);
  const { run, dispose } = page(core.client);
  await settle();
  expect(core.asked()).toBe(1);
  for (let event = 1; event <= 100; event += 1) {
    state = `run-${event}`;
    core.tell();
  }
  await settle();
  while (core.waiting.length) {
    core.waiting.shift()?.end();
    await settle();
  }
  expect(run.state()?.run?.id, "the page keeps an old answer").toBe("run-100");
  expect(core.asked(), "one read more for the whole stream").toBe(2);
  dispose();
});

test("a connection that is lost under a read is followed by a read on the next one", async () => {
  let state = "run-0";
  const first = connection(() => state);
  const { run, setClient, dispose } = page(first.client);
  await settle();
  state = "run-1";
  first.tell();
  setClient(undefined);
  first.waiting.shift()?.cut();
  await settle();
  expect(first.asked(), "nothing more is asked where nobody answers").toBe(1);
  const next = connection(() => state);
  setClient(() => next.client);
  await settle();
  next.waiting.shift()?.end();
  await settle();
  expect(run.state()?.run?.id).toBe("run-1");
  dispose();
});
