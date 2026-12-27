// The palette's row of a project's «Запустить» while its header is not on screen.
import { createEffect, createRoot, createSignal, flush } from "solid-js";
import { expect, test } from "vitest";
import type { CoreClient } from "../../ipc/client";
import { createRunReads } from "./run-reads";

/** A connection whose answers wait for the case; each has what was bound when it was asked for. */
function connection(label: () => string) {
  const listeners = new Set<(event: object) => void>();
  const waiting: { end(): void; cut(): void }[] = [];
  const client = {
    onEvent(listener: (event: object) => void) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    request() {
      const shown = {
        binding: { label: label(), revision: 1, confirmed: true },
        run: null,
      };
      return new Promise((end, cut) =>
        waiting.push({
          end: () => end(shown),
          cut: () => cut(new Error("The connection is closed")),
        }),
      );
    },
  } as unknown as CoreClient;
  return {
    client,
    waiting,
    tell: (id: string) => {
      for (const listener of listeners)
        listener({ ev: 1, name: "project.updated", data: { project: { id } } });
    },
  };
}

const settle = async () => {
  flush();
  await new Promise<void>((done) => setTimeout(done, 0));
  flush();
};

/** The row of project `p1`, on screen. */
function row(first: CoreClient) {
  return createRoot((dispose) => {
    const [client, setClient] = createSignal<CoreClient | undefined>(first);
    const reads = createRunReads(client);
    const seen: string[] = [];
    createEffect(
      () => reads.of("p1"),
      (item) => {
        seen.push(typeof item === "string" ? item : (item.label ?? ""));
      },
    );
    return { seen, setClient, dispose };
  });
}

test("a change that is told while the row is read is read after it", async () => {
  let label = "old";
  const core = connection(() => label);
  const { seen, dispose } = row(core.client);
  await settle();
  expect(core.waiting).toHaveLength(1);
  label = "new";
  core.tell("p1");
  core.tell("p1");
  core.tell("p2");
  await settle();
  expect(core.waiting, "one read at a time").toHaveLength(1);
  core.waiting.shift()?.end();
  await settle();
  core.waiting.shift()?.end();
  await settle();
  expect(seen.at(-1), "the row keeps an old answer").toBe("new");
  expect(core.waiting, "the reading ends").toHaveLength(0);
  dispose();
});

test("the next connection reads the row again, and it stays until then", async () => {
  let label = "old";
  const first = connection(() => label);
  const { seen, setClient, dispose } = row(first.client);
  await settle();
  first.waiting.shift()?.end();
  await settle();
  expect(seen.at(-1)).toBe("old");
  label = "new";
  setClient(undefined);
  await settle();
  const next = connection(() => label);
  setClient(() => next.client);
  await settle();
  expect(seen.at(-1), "the row stays while it is read").toBe("old");
  next.waiting.shift()?.end();
  await settle();
  expect(seen.at(-1), "the row is of the lost connection").toBe("new");
  dispose();
});
