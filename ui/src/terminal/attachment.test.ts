import { expect, it, vi } from "vitest";
import { fixtureTerminalId, fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness } from "../ipc/fake/harness";
import { encodeDataFrame, fromBase64, utf8, type Result } from "../ipc/wire";
import { TerminalAttachment } from "./attachment";

const epoch = fixtureWelcome.core.instance_id;

function setup() {
  const core = new CoreHarness();
  let stream = 0;
  const status = vi.fn();
  const callbacks: (() => void)[] = [];
  const display = {
    write: vi.fn((_bytes: Uint8Array, done: () => void) =>
      callbacks.push(done),
    ),
    reset: vi.fn(),
    resize: vi.fn(),
  };
  const view = new TerminalAttachment(
    fixtureTerminalId,
    display,
    status,
    "control",
  );
  function snapshot(snap: number, seq: number, bytes: number) {
    core.frame({
      t: "evt",
      stream,
      name: "stream.snapshot",
      data: {
        snap,
        seq,
        bytes,
        encoding: "vt-replay-1",
        generation: 1,
        cols: 32,
        rows: 14,
      },
    });
  }
  function data(
    kind: "snapshot" | "output",
    seq: number,
    bytes: number,
    last = false,
  ) {
    core.emit(
      encodeDataFrame({
        kind,
        seq,
        stream,
        last,
        bytes: new Uint8Array(bytes),
      }),
    );
  }
  core.onRequest = (request) => {
    if (request.op === "terminal.attach") {
      const result: Result<"terminal.attach"> = {
        stream: ++stream,
        mode: "control",
        mode_used: "snapshot",
        output_epoch: epoch,
        size: { cols: 32, rows: 14 },
        state: "running",
        generation: 1,
        seq_head: 5,
      };
      core.reply(request, result);
      if (stream === 1) {
        snapshot(1, 5, 2);
        data("snapshot", 5, 1);
        data("snapshot", 5, 1, true);
      } else {
        snapshot(1, 10, 0);
      }
    } else if (request.op === "terminal.detach") {
      core.reply(request, { stream });
    }
  };
  function commit() {
    const done = callbacks.shift();
    if (!done) throw new Error("No xterm write pending");
    done();
  }
  return { core, view, display, status, snapshot, data, commit };
}

it("returns snapshot and output credit only after xterm completes each write", async () => {
  const { core, view, display, data, commit } = setup();
  const client = await core.connect();
  await view.attach(client);
  expect(core.requests[0]?.args).toMatchObject({ window_bytes: 65_536 });
  data("output", 5, 65_536);
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledTimes(1));
  expect(display.reset).toHaveBeenCalledOnce();
  expect(display.resize).toHaveBeenCalledWith(32, 14);
  expect(core.acks).toEqual([]);
  commit();
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledTimes(2));
  expect(core.acks).toEqual([{ stream: 1, snap: 1, seq: 5 }]);
  commit();
  await vi.waitFor(() =>
    expect(core.acks).toEqual([
      { stream: 1, snap: 1, seq: 5 },
      { stream: 1, snap: 1, seq: 65_541 },
    ]),
  );
  view.dispose();
  client.close();
});

it("delivers input from before attachment ahead of later keys", async () => {
  const { core, view, display, status, commit } = setup();
  const client = await core.connect();
  const onRequest = core.onRequest;
  const received: string[] = [];
  core.onRequest = (request) => {
    if (request.op !== "terminal.input") {
      onRequest?.(request);
      return;
    }
    const { data } = request.args as { data: string };
    const bytes = fromBase64(data);
    received.push(new TextDecoder().decode(bytes));
    core.reply(request, { written: bytes.length });
  };
  const attaching = view.attach(client);
  const first = view.input(utf8.encode("Ж"));
  await attaching;
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledOnce());
  const second = view.input(utf8.encode("b"));
  expect(received).toEqual([]);
  commit();
  await vi.waitFor(() => expect(status).toHaveBeenLastCalledWith("attached"));
  await Promise.all([first, second, view.input(utf8.encode("c"))]);
  expect(received).toEqual(["Ж", "b", "c"]);
  view.dispose();
  client.close();
});

it("drops a gap and explicitly attaches a new snapshot without a resume cursor", async () => {
  const { core, view, display, data, commit } = setup();
  const client = await core.connect();
  await view.attach(client);
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledOnce());
  commit();
  await vi.waitFor(() => expect(core.acks).toHaveLength(1));
  data("output", 6, 1);
  await vi.waitFor(() =>
    expect(core.acks.at(-1)).toEqual({ stream: 2, snap: 1, seq: 10 }),
  );
  expect(core.requests.map(({ op }) => op)).toEqual([
    "terminal.attach",
    "terminal.detach",
    "terminal.attach",
  ]);
  expect(core.requests[2]?.args).not.toHaveProperty("resume");
  expect(display.write).toHaveBeenCalledOnce();
  view.dispose();
  client.close();
});

it("invalidates queued output and acknowledges a lagged replacement snapshot", async () => {
  const { core, view, display, snapshot, data, commit } = setup();
  const client = await core.connect();
  await view.attach(client);
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledOnce());
  commit();
  await vi.waitFor(() => expect(core.acks).toHaveLength(1));
  data("output", 5, 1);
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledTimes(2));
  data("output", 6, 1);
  core.frame({
    t: "evt",
    stream: 1,
    name: "stream.resync",
    data: { reason: "lagged" },
  });
  snapshot(2, 12, 0);
  commit();
  await vi.waitFor(() =>
    expect(core.acks).toEqual([
      { stream: 1, snap: 1, seq: 5 },
      { stream: 1, snap: 2, seq: 12 },
    ]),
  );
  expect(display.write).toHaveBeenCalledTimes(2);
  expect(display.reset).toHaveBeenCalledTimes(2);
  view.dispose();
  client.close();
});

it("recovers when unprocessed output exceeds its granted window", async () => {
  const { core, view, display, data, commit } = setup();
  const client = await core.connect();
  await view.attach(client);
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledOnce());
  commit();
  await vi.waitFor(() => expect(core.acks).toHaveLength(1));
  data("output", 5, 65_536);
  data("output", 65_541, 1);
  await vi.waitFor(() =>
    expect(core.acks.at(-1)).toEqual({ stream: 2, snap: 1, seq: 10 }),
  );
  expect(display.write).toHaveBeenCalledOnce();
  view.dispose();
  client.close();
});

it("resumes after detach and drops the cursor when the stream ends", async () => {
  const { core, view, display, status, commit } = setup();
  const client = await core.connect();
  await view.attach(client);
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledOnce());
  commit();
  await vi.waitFor(() => expect(status).toHaveBeenLastCalledWith("attached"));

  await view.detach();
  await view.attach(client);
  expect(core.requests.at(-1)).toMatchObject({
    op: "terminal.attach",
    args: { resume: { epoch, seq: 5 } },
  });
  await vi.waitFor(() => expect(status).toHaveBeenLastCalledWith("attached"));

  core.frame({
    t: "evt",
    stream: 2,
    name: "stream.ended",
    data: { reason: "closed", final_seq: 10 },
  });
  await vi.waitFor(() => expect(status).toHaveBeenLastCalledWith("ended"));
  await view.attach(client);
  expect(core.requests.at(-1)?.op).toBe("terminal.attach");
  expect(core.requests.at(-1)?.args).not.toHaveProperty("resume");
  view.dispose();
  client.close();
});

it("detaches the stream opened by an invalid attach result", async () => {
  const { core, view, status } = setup();
  const client = await core.connect();
  core.onRequest = (request) => {
    if (request.op === "terminal.attach") {
      const invalid: Result<"terminal.attach"> = {
        stream: 7,
        mode: "control",
        mode_used: "replay",
        output_epoch: epoch,
        size: { cols: 32, rows: 14 },
        state: "running",
        generation: 1,
        seq_head: 5,
      };
      core.reply(request, invalid);
    } else if (request.op === "terminal.detach") {
      core.reply(request, { stream: 7 });
    }
  };
  await view.attach(client);

  await vi.waitFor(() =>
    expect(core.requests.at(-1)).toMatchObject({
      op: "terminal.detach",
      args: { stream: 7 },
    }),
  );
  expect(status).toHaveBeenLastCalledWith(
    "error",
    new Error("Invalid terminal attachment result"),
  );
  client.close();
});
