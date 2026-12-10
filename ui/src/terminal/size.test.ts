import { expect, it } from "vitest";
import { fixtureTerminalId, fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness } from "../ipc/fake/harness";
import type { Result } from "../ipc/wire";
import { TerminalAttachment } from "./attachment";
import {
  fontForColumns,
  fontForGrid,
  MIN_FONT_SIZE,
  wantedAtBase,
} from "./size";

const epoch = fixtureWelcome.core.instance_id;

it("keeps the base font when the columns fit", () => {
  expect(
    fontForColumns({ available: 1350, cols: 44, cell: 7.8, base: 13 }),
  ).toBe(13);
});

it("shrinks the font so the PTY's columns fit a phone, down to a minimum", () => {
  const phone = { available: 358, cell: 7.8, base: 13 };
  expect(fontForColumns({ ...phone, cols: 50 })).toBe(11);
  expect(fontForColumns({ ...phone, cols: 60 })).toBe(9);
  expect(fontForColumns({ ...phone, cols: 80 })).toBe(MIN_FONT_SIZE);
  expect(fontForColumns({ ...phone, cols: 140 })).toBe(MIN_FONT_SIZE);
});

it("fits the grid by height as well as by width", () => {
  const cell = { width: 7.8, height: 15 };
  const grid = { cols: 40, rows: 40, cell, base: 13 };
  // Wide enough for 40 columns, but only 450 px for 40 rows of 15 px.
  expect(fontForGrid({ ...grid, width: 800, height: 450 })).toBe(
    Math.floor((13 * 450) / (40 * 15)),
  );
  // Width limits when the box is tall.
  expect(fontForGrid({ ...grid, width: 250, height: 2000 })).toBe(
    fontForColumns({ available: 250, cols: 40, cell: cell.width, base: 13 }),
  );
  expect(fontForGrid({ ...grid, width: 800, height: 2000 })).toBe(13);
  expect(fontForGrid({ ...grid, width: 100, height: 100 })).toBe(MIN_FONT_SIZE);
});

it("gives the base font for a box that has no size yet", () => {
  expect(fontForColumns({ available: 0, cols: 80, cell: 7.8, base: 13 })).toBe(
    13,
  );
  expect(fontForColumns({ available: 300, cols: 80, cell: 0, base: 13 })).toBe(
    13,
  );
});

it("turns a size proposed at a small font into the size at the base font", () => {
  expect(wantedAtBase({ cols: 80, rows: 50 }, 13, 13)).toEqual({
    cols: 80,
    rows: 50,
  });
  expect(wantedAtBase({ cols: 80, rows: 50 }, 9, 13)).toEqual({
    cols: 55,
    rows: 34,
  });
  expect(wantedAtBase({ cols: 1, rows: 1 }, 8, 13)).toEqual({
    cols: 2,
    rows: 1,
  });
});

async function attached(result: Partial<Result<"terminal.attach">>) {
  const core = new CoreHarness();
  const owners: boolean[] = [];
  const view = new TerminalAttachment(
    fixtureTerminalId,
    { write: (_bytes, done) => done(), reset: () => {}, resize: () => {} },
    () => {},
    "control",
    (owner) => owners.push(owner),
  );
  core.onRequest = (request) => {
    if (request.op === "terminal.attach") {
      const reply: Result<"terminal.attach"> = {
        stream: 1,
        mode: "control",
        mode_used: "snapshot",
        output_epoch: epoch,
        size: { cols: 32, rows: 14 },
        state: "running",
        generation: 1,
        seq_head: 0,
        ...result,
      };
      core.reply(request, reply);
      core.frame({
        t: "evt",
        stream: 1,
        name: "stream.snapshot",
        data: {
          snap: 1,
          seq: 0,
          bytes: 0,
          encoding: "vt-replay-1",
          generation: 1,
          cols: 32,
          rows: 14,
        },
      });
    } else if (request.op === "terminal.resize") {
      core.reply(request, { size: { cols: 32, rows: 14 } });
    } else if (request.op === "terminal.detach") {
      core.reply(request, { stream: 1 });
    }
  };
  const client = await core.connect();
  await view.attach(client);
  await waitFor(() => owners.length > 0);
  return { core, view, owners };
}

async function waitFor(condition: () => boolean) {
  for (let turn = 0; turn < 50 && !condition(); turn++)
    await new Promise((done) => setTimeout(done, 0));
  expect(condition()).toBe(true);
}

it("reads the size owner from the attach result and from stream.size_owner", async () => {
  const { core, view, owners } = await attached({ size_owner: false });
  expect(view.ownsSize).toBe(false);
  expect(owners).toEqual([false]);

  core.frame({
    t: "evt",
    stream: 1,
    name: "stream.size_owner",
    data: { owner: true },
  });
  await waitFor(() => owners.length === 2);
  expect(view.ownsSize).toBe(true);
  expect(owners).toEqual([false, true]);

  core.frame({
    t: "evt",
    stream: 1,
    name: "stream.size_owner",
    data: { owner: false },
  });
  await waitFor(() => owners.length === 3);
  expect(view.ownsSize).toBe(false);
});

it("treats a core without size owners as the owner", async () => {
  const { view, owners } = await attached({});
  expect(view.ownsSize).toBe(true);
  expect(owners).toEqual([true]);
});

it("sends the claim flag only when asked to claim", async () => {
  const { core, view } = await attached({ size_owner: false });
  const resizes = () =>
    core.requests.filter((request) => request.op === "terminal.resize");
  // The view takes requests once its snapshot is applied.
  await waitFor(() => {
    void view.resize({ cols: 44, rows: 30 });
    return resizes().length > 0;
  });
  await view.resize({ cols: 44, rows: 30 }, true);
  expect(resizes()[0]?.args).toEqual({
    stream: 1,
    expect_generation: 1,
    cols: 44,
    rows: 30,
  });
  expect(resizes().at(-1)?.args).toEqual({
    stream: 1,
    expect_generation: 1,
    cols: 44,
    rows: 30,
    claim: true,
  });
});
