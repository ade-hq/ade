import type { Terminal } from "@xterm/xterm";
import { afterEach, expect, it, vi } from "vitest";
import { deferred } from "../ipc/client";
import { fixtureTerminalId, fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness } from "../ipc/fake/harness";
import type { Result } from "../ipc/wire";
import { TerminalAttachment } from "./attachment";
import { terminalRepair, type RepairCheck } from "./repair";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn(async () => undefined) }));
vi.mock("@tauri-apps/api/core", () => ({ invoke, isTauri: () => true }));

const check: RepairCheck = {
  oldCols: 100,
  newCols: 64,
  elapsedMs: 500,
  renderBefore: 0,
  late: false,
};

function setupRepair() {
  vi.useFakeTimers();
  const document = Object.assign(new EventTarget(), {
    visibilityState: "visible",
  });
  vi.stubGlobal("document", document);
  let intersect: (entries: { isIntersecting: boolean }[]) => void = () => {};
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(callback: typeof intersect) {
        intersect = callback;
      }
      observe() {}
      disconnect() {}
    },
  );
  const host = {
    isConnected: true,
    getClientRects: () => [1],
  } as unknown as HTMLElement;
  const terminal = {
    rows: 1,
    modes: { synchronizedOutputMode: false },
    buffer: {
      active: {
        type: "normal",
        viewportY: 0,
        baseY: 0,
        length: 1,
        getLine: () => ({ translateToString: () => "visible text" }),
      },
    },
    refresh: vi.fn(),
    hasSelection: () => false,
    onScroll: () => ({ dispose() {} }),
    onSelectionChange: () => ({ dispose() {} }),
  } as unknown as Terminal;
  const snapshot = vi.fn<(check: RepairCheck) => void>();
  const repair = terminalRepair(terminal, host, {
    connected: () => true,
    hasDrawn: () => false,
    hasOutputBytes: () => true,
    renderer: () => "dom",
    snapshot,
  });
  intersect([{ isIntersecting: true }]);
  return {
    repair,
    terminal,
    snapshot,
    intersect: (...visible: boolean[]) =>
      intersect(visible.map((isIntersecting) => ({ isIntersecting }))),
  };
}

afterEach(() => {
  vi.clearAllMocks();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it.each([true, false])(
  "asks once after a missed redraw and reports the snapshot render result (%s)",
  async (painted) => {
    const { repair, snapshot, terminal } = setupRepair();
    repair.schedule(check);
    await vi.advanceTimersByTimeAsync(600);
    expect(terminal.refresh).toHaveBeenCalledExactlyOnceWith(0, 0);
    expect(
      snapshot,
      "text with no render must request a fresh snapshot",
    ).toHaveBeenCalledOnce();
    expect(invoke).not.toHaveBeenCalled();

    // An empty reset can render before the snapshot has been parsed.
    repair.rendered();
    const beforeSnapshotPaint = repair.renderCount();
    const recovery = snapshot.mock.calls[0]![0];
    type Complete = (
      check: RepairCheck,
      attached: boolean,
      renderBefore?: number,
    ) => void;
    (repair.completed as Complete)(recovery, true, beforeSnapshotPaint);
    if (painted) repair.rendered();
    await vi.advanceTimersByTimeAsync(2000);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("terminal_view_repair", {
      result: painted ? "repaired" : "not repaired",
      renderer: "dom",
      oldCols: 100,
      newCols: 64,
      elapsedMs: 500,
    });
    expect(snapshot).toHaveBeenCalledOnce();
    repair.dispose();
  },
);

it("resumes a queued look when a hidden pane is shown", async () => {
  const { repair, terminal, snapshot, intersect } = setupRepair();
  repair.schedule(check);
  await vi.advanceTimersByTimeAsync(250);
  intersect(false);
  await vi.advanceTimersByTimeAsync(600);
  expect(snapshot).not.toHaveBeenCalled();
  expect(invoke).not.toHaveBeenCalled();

  intersect(false, true);
  repair.rendered();
  await vi.advanceTimersByTimeAsync(600);
  expect(terminal.refresh).toHaveBeenCalledOnce();
  expect(snapshot).not.toHaveBeenCalled();
  expect(invoke).toHaveBeenCalledExactlyOnceWith(
    "terminal_view_repair",
    expect.objectContaining({ result: "repaired" }),
  );
  repair.dispose();
});

it("reports a failed late-size attachment as not repaired", async () => {
  const { repair, snapshot } = setupRepair();
  repair.schedule({ ...check, elapsedMs: 2500, late: true });
  await vi.advanceTimersByTimeAsync(250);
  expect(snapshot).toHaveBeenCalledOnce();
  repair.completed(snapshot.mock.calls[0]![0], false);
  expect(invoke).toHaveBeenCalledExactlyOnceWith(
    "terminal_view_repair",
    expect.objectContaining({ result: "not repaired" }),
  );
  repair.dispose();
});

it("keeps the displayed text and selection when the core disconnects during a deferred reset", async () => {
  const core = new CoreHarness();
  const status = vi.fn();
  const waiting = deferred<void>();
  const release = deferred<void>();
  const resetFinished = deferred<void>();
  const screen = { text: "earlier terminal output", selection: "earlier" };
  const view = new TerminalAttachment(
    fixtureTerminalId,
    {
      async reset(canApply?: () => boolean) {
        waiting.resolve();
        await release.promise;
        if (canApply?.() !== false) {
          screen.text = "";
          screen.selection = "";
        }
        resetFinished.resolve();
      },
      resize: vi.fn(),
      write: vi.fn(),
    },
    status,
  );
  const client = await core.connect();
  core.onRequest = (request) => {
    if (request.op !== "terminal.attach") return;
    core.reply(request, {
      stream: 1,
      mode: "control",
      mode_used: "snapshot",
      generation: 1,
      state: "running",
      size: { cols: 64, rows: 18 },
      output_epoch: fixtureWelcome.core.instance_id,
      seq_head: 5,
    } satisfies Result<"terminal.attach">);
    core.frame({
      t: "evt",
      stream: 1,
      name: "stream.snapshot",
      data: {
        snap: 1,
        seq: 5,
        generation: 1,
        cols: 64,
        rows: 18,
        bytes: 0,
        encoding: "vt-replay-1",
      },
    });
  };

  await view.attach(client);
  await waiting.promise;
  expect(screen.selection).toBe("earlier");
  core.disconnect();
  expect(status).toHaveBeenLastCalledWith("error", expect.any(Error));
  release.resolve();
  await resetFinished.promise;
  expect(screen).toEqual({
    text: "earlier terminal output",
    selection: "earlier",
  });
  expect(core.acks).toEqual([]);
  view.dispose();
});
