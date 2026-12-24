// ADE-685: an open part whose first read was cut fills itself with the next
// connection, and a refused read is not repeated on its own.
import { createRoot, createSignal, flush } from "solid-js";
import { expect, test } from "vitest";
import type { CoreActions } from "../data/projects-source";
import type { CoreClient } from "../ipc/client";
import { CoreHarness } from "../ipc/fake/harness";
import { createAction } from "./action";
import { createReadAgain } from "./read-again";

async function setup() {
  const first = await new CoreHarness().connect();
  const next = await new CoreHarness().connect();
  /** How each read ends, in order; the last one repeats. */
  const ends: ("cut" | "read")[] = [];
  let reads = 0;
  return createRoot((dispose) => {
    const [client, setClient] = createSignal<CoreClient | undefined>(first);
    const [open, setOpen] = createSignal(false);
    const [found, setFound] = createSignal(false);
    const core = {
      terminalClient: client,
      phase: () => null,
    } as unknown as CoreActions;
    const action = createAction(core);
    const ask = createReadAgain(
      core,
      () => open() && !found() && !action.running(),
      async () => {
        const end = ends[Math.min(reads, ends.length - 1)];
        reads += 1;
        await action.run(async () => {
          await Promise.resolve();
          if (end === "cut") throw new Error("cut");
          setFound(true);
        }, "shown");
      },
    );
    /** Lets a read that has started come to its end. */
    const settle = async () => {
      flush();
      await new Promise<void>((done) => setTimeout(done, 0));
      flush();
    };
    return {
      ends,
      next,
      dispose,
      found,
      reads: () => reads,
      async press() {
        setOpen(true);
        void ask();
        await settle();
      },
      async close() {
        setOpen(false);
        await settle();
      },
      async show(shown: CoreClient | undefined) {
        setClient(() => shown);
        await settle();
      },
    };
  });
}

test("a cut read is asked once more on the next connection", async () => {
  const part = await setup();
  part.ends.push("cut", "read");
  await part.press();
  // The same connection: nothing is asked by itself.
  expect(part.reads()).toBe(1);
  await part.show(undefined);
  expect(part.reads()).toBe(1);
  await part.show(part.next);
  expect(part.reads()).toBe(2);
  expect(part.found()).toBe(true);
  part.dispose();
});

test("a part opened without a connection reads when there is one", async () => {
  const part = await setup();
  part.ends.push("cut", "read");
  await part.show(undefined);
  await part.press();
  expect(part.reads()).toBe(1);
  await part.show(part.next);
  expect(part.reads()).toBe(2);
  expect(part.found()).toBe(true);
  part.dispose();
});

test("a part that is closed or has its answer reads nothing on a new connection", async () => {
  const closed = await setup();
  closed.ends.push("cut");
  await closed.press();
  await closed.close();
  await closed.show(closed.next);
  expect(closed.reads()).toBe(1);
  closed.dispose();

  const filled = await setup();
  filled.ends.push("read");
  await filled.press();
  await filled.show(filled.next);
  expect(filled.reads()).toBe(1);
  filled.dispose();
});
