// The line of an account move asks until the move has settled, over a lost connection too.
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { CoreClient } from "../ipc/client";
import type { Common_AccountMove } from "../ipc/wire.generated";
import { followMove } from "./move-follow";

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

const move = (state: Common_AccountMove["state"], id = "m1") =>
  ({ move_id: id, role_id: "r1", state }) as Common_AccountMove;

/** A connection that answers with `state`, or is lost while it is null. */
function connection(state: () => Common_AccountMove["state"] | null) {
  const request = vi.fn(async () => {
    const now = state();
    if (!now) throw new Error("The connection is closed");
    return { move: move(now) };
  });
  return { client: { request } as unknown as CoreClient, request };
}

async function second() {
  await vi.advanceTimersByTimeAsync(1000);
  flush();
}

test("a move goes on being read on the connection after a lost one", async () => {
  const first = connection(() => null);
  const next = connection(() => "done");
  const { shown, setClient, dispose } = createRoot((dispose) => {
    const [client, setClient] = createSignal<CoreClient | undefined>(
      first.client,
    );
    const [shown, setShown] = createSignal(move("stopping"));
    followMove({ client, move: shown, told: setShown });
    return { shown, setClient, dispose };
  });
  flush();
  await second();
  expect(first.request).toHaveBeenCalledTimes(1);
  setClient(undefined);
  flush();
  await second();
  await second();
  expect(first.request, "nobody is asked meanwhile").toHaveBeenCalledTimes(1);
  setClient(() => next.client);
  flush();
  await second();
  expect(shown().state, "the line stands at an old step").toBe("done");
  await second();
  expect(next.request, "a settled move is not asked for").toHaveBeenCalledTimes(
    1,
  );
  dispose();
});

test("two reads in a row that fail on one connection end the asking", async () => {
  const lost = connection(() => null);
  const dispose = createRoot((dispose) => {
    followMove({
      client: () => lost.client,
      move: () => move("stopping"),
      told: () => undefined,
    });
    return dispose;
  });
  flush();
  for (let at = 0; at < 5; at += 1) await second();
  expect(lost.request).toHaveBeenCalledTimes(2);
  dispose();
});

test("the next move is read after one whose reads have failed", async () => {
  const lost = connection(() => null);
  const { setShown, dispose } = createRoot((dispose) => {
    const [shown, setShown] = createSignal(move("stopping"));
    followMove({
      client: () => lost.client,
      move: shown,
      told: () => undefined,
    });
    return { setShown, dispose };
  });
  flush();
  for (let at = 0; at < 3; at += 1) await second();
  expect(lost.request).toHaveBeenCalledTimes(2);
  setShown(move("stopping", "m2"));
  flush();
  await second();
  expect(
    lost.request,
    "the next move is not followed",
  ).toHaveBeenLastCalledWith("account.move.get", { move_id: "m2" });
  dispose();
});

/** A connection whose reads wait until the case answers them, in any order. */
function held() {
  const reads: {
    move: string;
    answer(state: Common_AccountMove["state"]): Promise<void>;
    fail(): Promise<void>;
  }[] = [];
  const settled = async () => {
    await vi.advanceTimersByTimeAsync(0);
    flush();
  };
  const request = (_op: string, args: { move_id: string }) =>
    new Promise((resolve, reject) => {
      const id = args.move_id;
      reads.push({
        move: id,
        answer(state) {
          resolve({ move: move(state, id) });
          return settled();
        },
        fail() {
          reject(new Error("The core did not answer"));
          return settled();
        },
      });
    });
  return { client: { request } as unknown as CoreClient, reads };
}

/** The line of one role over a held connection, and what it was told. */
function line() {
  const { client, reads } = held();
  const told: string[] = [];
  const { setShown, dispose } = createRoot((dispose) => {
    const [shown, setShown] = createSignal(move("stopping"));
    followMove({
      client: () => client,
      move: shown,
      told: (next) => {
        told.push(`${next.move_id} ${next.state}`);
        setShown(next);
      },
    });
    return { setShown, dispose };
  });
  flush();
  const show = (next: Common_AccountMove) => {
    setShown(next);
    flush();
  };
  return { reads, told, show, dispose };
}

test("an answer about the move before is not told, and the next one is followed", async () => {
  const { reads, told, show, dispose } = line();
  await second();
  show(move("stopping", "m2"));
  await reads[0]?.answer("done");
  expect(told, "the line shows the move before").toEqual([]);
  await second();
  await reads[1]?.answer("done");
  expect(reads.map((read) => read.move)).toEqual(["m1", "m2"]);
  expect(told).toEqual(["m2 done"]);
  dispose();
});

test("a late failure of the move before leaves the count of the next one", async () => {
  const { reads, show, dispose } = line();
  await second();
  show(move("stopping", "m2"));
  await second();
  await reads[1]?.fail();
  await reads[0]?.fail();
  await second();
  await reads[2]?.fail();
  for (let at = 0; at < 3; at += 1) await second();
  expect(
    reads.map((read) => read.move),
    "the next move is asked for once too often",
  ).toEqual(["m1", "m2", "m2"]);
  dispose();
});

test("an answer is told when the same move was told anew meanwhile", async () => {
  const { reads, told, show, dispose } = line();
  await second();
  show(move("starting"));
  await reads[0]?.answer("done");
  expect(told, "the answer is lost").toEqual(["m1 done"]);
  dispose();
});

test("an answer after the line has gone is told to nobody", async () => {
  const { reads, told, dispose } = line();
  await second();
  dispose();
  await reads[0]?.answer("done");
  expect(told, "a line that has gone is told").toEqual([]);
});
