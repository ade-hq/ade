import { expect, it, vi } from "vitest";
import { fixtureTerminalId, fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness } from "../ipc/fake/harness";
import { encodeDataFrame, fromBase64, utf8, type Result } from "../ipc/wire";
import type { Common_Terminal } from "../ipc/wire.generated";
import { TerminalAttachment } from "./attachment";

const epoch = fixtureWelcome.core.instance_id;

function setup(state: Result<"terminal.attach">["state"] = "running") {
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
        state,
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
    } else if (request.op === "terminal.input") {
      core.reply(request, { written: 1 });
    } else if (request.op === "terminal.resize") {
      core.reply(request, { size: request.args });
    }
  };
  function commit() {
    const done = callbacks.shift();
    if (!done) throw new Error("No xterm write pending");
    done();
  }
  return { core, view, display, status, snapshot, data, commit };
}

function runningUpdate(
  core: CoreHarness,
  { id = fixtureTerminalId, generation = 1, ev = 1 } = {},
) {
  const terminal: Common_Terminal = {
    id,
    generation,
    state: "running",
    project_id: null,
    worktree_id: null,
    cwd: "/demo",
    shell: { program: "/bin/sh", args: [] },
    title: "demo",
    title_user: null,
    title_program: null,
    size: { cols: 32, rows: 14 },
    process: { pid: 42, started: "1", boot: fixtureWelcome.core.boot },
    exit: null,
    survivors: "none",
    output_epoch: epoch,
    seq_head: 5,
    attached: 1,
    position: 0,
    created_at: fixtureWelcome.core.started_at,
  };
  core.frame({
    t: "evt",
    sub: 1,
    ev,
    name: "terminal.updated",
    data: { terminal },
  });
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

it.each(["before", "after"] as const)(
  "enables input and resize when a starting generation runs %s snapshot completion",
  async (when) => {
    const { core, view, display, status, commit } = setup("starting");
    const client = await core.connect();
    const size = { cols: 40, rows: 18 };

    const attaching = view.attach(client);
    const earlyInput = expect(view.input(utf8.encode("a"))).rejects.toThrow(
      "Terminal did not attach for input",
    );
    await attaching;
    await vi.waitFor(() => expect(display.write).toHaveBeenCalledOnce());
    await view.resize(size);
    if (when === "before") runningUpdate(core);
    commit();
    await vi.waitFor(() => expect(status).toHaveBeenLastCalledWith("attached"));
    await earlyInput;
    expect(core.requests.map(({ op }) => op)).toEqual(["terminal.attach"]);

    if (when === "after") {
      await view.input(utf8.encode("a"));
      await view.resize(size);
      runningUpdate(core);
    }
    await view.input(utf8.encode("x"));
    await view.resize(size);
    expect(core.requests.slice(1)).toMatchObject([
      {
        op: "terminal.input",
        args: { stream: 1, expect_generation: 1, data: "eA==" },
      },
      {
        op: "terminal.resize",
        args: { stream: 1, expect_generation: 1, ...size },
      },
    ]);
    expect(
      status.mock.calls.filter(([state]) => state === "attached"),
    ).toHaveLength(when === "after" ? 2 : 1);
    view.dispose();
    client.close();
  },
);

it("ignores running updates for other terminals and newer generations", async () => {
  const { core, view, display, status, commit } = setup("starting");
  const client = await core.connect();
  await view.attach(client);
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledOnce());
  commit();
  await vi.waitFor(() => expect(status).toHaveBeenLastCalledWith("attached"));

  runningUpdate(core, { id: epoch });
  runningUpdate(core, { generation: 2, ev: 2 });
  await view.input(utf8.encode("x"));
  await view.resize({ cols: 40, rows: 18 });
  expect(core.requests.map(({ op }) => op)).toEqual(["terminal.attach"]);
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

it("marks as live only what the program writes after the attachment", async () => {
  const { core, view, display, data, commit } = setup();
  const live = () => (display.write.mock.calls as unknown[][]).map((c) => c[2]);
  const client = await core.connect();
  await view.attach(client);
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledTimes(1));
  commit();
  data("output", 5, 3);
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledTimes(2));
  commit();
  await vi.waitFor(() => expect(core.acks.at(-1)).toMatchObject({ seq: 8 }));
  expect(live()).toEqual([false, true]);

  // Back after four more bytes: they are a replay, the next two are live, and
  // one frame carries both.
  await view.detach();
  core.onRequest = (request) => {
    if (request.op !== "terminal.attach") return;
    expect(request.args).toMatchObject({ resume: { epoch, seq: 8 } });
    core.reply(request, {
      stream: 2,
      mode: "control",
      mode_used: "replay",
      output_epoch: epoch,
      size: { cols: 32, rows: 14 },
      state: "running",
      generation: 1,
      seq_head: 12,
    } satisfies Result<"terminal.attach">);
  };
  await view.attach(client);
  core.emit(
    encodeDataFrame({
      kind: "output",
      seq: 8,
      stream: 2,
      last: false,
      bytes: new Uint8Array(6),
    }),
  );
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledTimes(3));
  commit();
  await vi.waitFor(() => expect(display.write).toHaveBeenCalledTimes(4));
  commit();
  await vi.waitFor(() => expect(core.acks.at(-1)).toMatchObject({ seq: 14 }));
  expect(live()).toEqual([false, true, false, true]);
  expect(display.write.mock.calls.slice(2).map(([b]) => b.length)).toEqual([
    4, 2,
  ]);
  view.dispose();
  client.close();
});
