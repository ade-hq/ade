// ADE-26: «Локальные модели» in «Настройки» open while core stops and starts
// being able to read the preferences file (local-engines.md 11.4). After such
// an answer to a reading or a saving only the message stays; the values come
// back with the next reading that succeeds.
import { createRoot, createSignal, flush } from "solid-js";
import { expect, test } from "vitest";
import { createAction } from "../core/action";
import type { CoreActions } from "../data/projects-source";
import { CoreError, type CoreClient } from "../ipc/client";
import { CoreHarness } from "../ipc/fake/harness";
import { createKeptFreeValues } from "./kept-free-values";

type Refusal = Parameters<CoreHarness["refuse"]>[1];

/** A refusal as core sends it: `retryable` by code and `admitted` false. */
function refusal(
  code: "unavailable" | "permission_denied",
  details: Record<string, unknown>,
): Refusal {
  return {
    code,
    message: code,
    retryable: code === "unavailable",
    admitted: false,
    details,
  };
}

const unreadableFile = refusal("unavailable", { dependency: "preferences" });

async function section() {
  /** What core answers about the preferences file: `true` while it reads. */
  const file = { readable: true, refusal: unreadableFile };
  const saved: Record<string, number> = {
    gpu_kept_free_with_screen_gib: 6,
    gpu_kept_free_without_screen_gib: 2,
  };
  const connect = async () => {
    const harness = new CoreHarness();
    harness.onRequest = (request) => {
      setTimeout(() => {
        const args = request.args as { id: string; value?: number };
        if (!file.readable) return harness.refuse(request, file.refusal);
        if (request.op === "settings.set" && args.value !== undefined)
          saved[args.id] = args.value;
        harness.reply(request, {
          id: args.id,
          value: saved[args.id],
          configured: true,
        });
      });
    };
    return harness.connect();
  };
  const first = await connect();
  return createRoot((dispose) => {
    const [client, setClient] = createSignal<CoreClient | undefined>(first);
    const core = {
      terminalClient: client,
      connection: () => ({ state: "live" }),
      phase: () => null,
    } as unknown as CoreActions;
    const action = createAction(core);
    const kept = createKeptFreeValues(core);
    const settle = async () => {
      for (let turn = 0; turn < 3; turn += 1) {
        flush();
        await new Promise<void>((done) => setTimeout(done, 0));
      }
      flush();
    };
    return {
      file,
      action,
      kept,
      dispose,
      settle,
      /** The connection to core drops and another one stands. */
      async reconnect() {
        setClient(undefined);
        await settle();
        const next = await connect();
        setClient(() => next);
        await settle();
      },
    };
  });
}

test("the values go beside the message after a reconnection that cannot read the file, and come back once it reads", async () => {
  const open = await section();
  await open.settle();
  expect(open.kept.values()).toEqual({
    gpu_kept_free_with_screen_gib: 6,
    gpu_kept_free_without_screen_gib: 2,
  });
  expect(open.kept.unreadable()).toBe(false);

  open.file.readable = false;
  await open.reconnect();
  expect(open.kept.values()).toEqual({});
  expect(open.kept.unreadable()).toBe(true);

  open.file.readable = true;
  await open.reconnect();
  expect(open.kept.values()).toEqual({
    gpu_kept_free_with_screen_gib: 6,
    gpu_kept_free_without_screen_gib: 2,
  });
  expect(open.kept.unreadable()).toBe(false);
  open.dispose();
});

test("a saving that finds the file unreadable leaves only the message and no error of the form", async () => {
  const open = await section();
  await open.settle();

  open.file.readable = false;
  const done = open.action.run(
    () => open.kept.save("gpu_kept_free_with_screen_gib", 8),
    "shown",
  );
  await open.settle();
  expect(await done).toBe(true);
  expect(open.action.error()).toBeNull();
  expect(open.kept.values()).toEqual({});
  expect(open.kept.unreadable()).toBe(true);

  open.file.readable = true;
  await open.reconnect();
  expect(open.kept.values()).toEqual({
    gpu_kept_free_with_screen_gib: 6,
    gpu_kept_free_without_screen_gib: 2,
  });
  expect(open.kept.unreadable()).toBe(false);
  open.dispose();
});

test("another refusal of a saving stays an error of the form and keeps the values", async () => {
  const open = await section();
  await open.settle();

  open.file.readable = false;
  open.file.refusal = refusal("permission_denied", { reason: "owner_only" });
  const done = open.action.run(
    () => open.kept.save("gpu_kept_free_with_screen_gib", 8),
    "shown",
  );
  await open.settle();
  expect(await done).toBe(false);
  const error = open.action.error();
  expect(error).toBeInstanceOf(CoreError);
  expect(error instanceof CoreError && error.code).toBe("permission_denied");
  expect(open.kept.values()).toEqual({
    gpu_kept_free_with_screen_gib: 6,
    gpu_kept_free_without_screen_gib: 2,
  });
  expect(open.kept.unreadable()).toBe(false);
  open.dispose();
});
