import { flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BridgeEnded, BridgeError, type Carrier } from "../ipc/carriers";
import {
  ClosedHere,
  CoreBye,
  CoreClient,
  CoreSilent,
  deferred,
} from "../ipc/client";
import { fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness } from "../ipc/fake/harness";
import { createCoreSource, type CoreSource } from "./core-source";
import { connectionProblem } from "./projects-source";
import { CoreNotReady, startReason } from "./start-reason";

const noEndpoint = new BridgeError(
  "core_unreachable",
  "connect to the core did not finish within 10s",
  "no_answer",
);
const exited = new BridgeError(
  "core_unreachable",
  "Windows core: the detached core exited (101)",
  "exited",
);
const previousCore = new BridgeError(
  "core_unreachable",
  "wait for the previous core did not finish within 1s",
  "previous_core",
);
const pending = new BridgeError(
  "core_unreachable",
  "core startup: a previous start is still within its window",
  "pending",
);

function status(state: "starting" | "ready") {
  return {
    core: { ...fixtureWelcome.core, state },
    store: {
      state: state === "ready" ? "ok" : "opening",
      schema_version: 26,
      path: "/fixture/store",
      last_backup: null,
      last_backup_missing: false,
    },
    projects_root: "/fixture",
    limits: fixtureWelcome.limits,
  };
}

/** Answers everything a start asks. */
function serve(core: CoreHarness, state: "starting" | "ready" = "ready") {
  core.onRequest = (request) => {
    if (request.op === "core.status") core.reply(request, status(state));
    else if (request.op === "events.subscribe")
      core.reply(request, {
        sub: 1,
        cursor: { epoch: fixtureWelcome.core.instance_id, ev: 1 },
        snapshot: { projects: [] },
      });
  };
}

/** The reason on the screen and whether a try runs; null without a reason. */
function shown(source: CoreSource) {
  flush();
  const problem = connectionProblem(source.core.connection());
  return (
    problem && { error: problem.error, trying: problem.retryInMs === null }
  );
}

/** Each try ends when the test says so; the next one starts on `retry`. */
function controlled() {
  const tries: ReturnType<typeof deferred<CoreClient>>[] = [];
  const reasons: string[] = [];
  const source = createCoreSource({
    connect: () => {
      const next = deferred<CoreClient>();
      tries.push(next);
      return next.promise;
    },
    listRepositories: async () => [],
    wait: (_ms, cancel) => cancel,
    recordReason: (reason) => reasons.push(reason),
  });
  const fail = async (error: Error) => {
    tries.at(-1)?.reject(error);
    await vi.waitFor(() => {
      flush();
      expect(source.core.connection().state).toBe("failed");
    });
  };
  const again = async () => {
    const before = tries.length;
    source.core.retry();
    await vi.waitFor(() => expect(tries).toHaveLength(before + 1));
  };
  return { source, tries, reasons, fail, again };
}

afterEach(() => vi.useRealTimers());

describe("why there is no core", () => {
  it("keeps the reason during a try, replaces it by a newer one and drops it with a core", async () => {
    const { source, tries, reasons, fail, again } = controlled();
    source.start();
    try {
      expect(shown(source)).toBeNull();
      await fail(noEndpoint);
      expect(shown(source)).toEqual({ error: noEndpoint, trying: false });
      await again();
      expect(shown(source)).toEqual({ error: noEndpoint, trying: true });
      await fail(exited);
      expect(shown(source)).toEqual({ error: exited, trying: false });
      await again();
      expect(shown(source)).toEqual({ error: exited, trying: true });
      const core = new CoreHarness();
      serve(core);
      tries.at(-1)?.resolve(await core.connect());
      await vi.waitFor(() => {
        flush();
        expect(source.core.connection()).toEqual({ state: "live" });
      });
      expect(shown(source)).toBeNull();
      expect(reasons).toHaveLength(2);
    } finally {
      source.stop();
    }
  });

  it("records a reason once per change, not once per try", async () => {
    const { source, reasons, fail, again } = controlled();
    source.start();
    try {
      await fail(noEndpoint);
      await again();
      await fail(noEndpoint);
      await again();
      await fail(exited);
      await again();
      await fail(noEndpoint);
      expect(reasons).toEqual([
        "no_answer: core_unreachable: connect to the core did not finish within 10s",
        "exited: core_unreachable: Windows core: the detached core exited (101)",
        "no_answer: core_unreachable: connect to the core did not finish within 10s",
      ]);
    } finally {
      source.stop();
    }
  });

  it("does not let a try still under way hide why the one before it failed", async () => {
    const { source, reasons, fail, again } = controlled();
    source.start();
    try {
      await fail(exited);
      await again();
      await fail(pending);
      expect(shown(source)).toEqual({ error: exited, trying: false });
      expect(reasons).toHaveLength(1);
    } finally {
      source.stop();
    }
  });

  it("shows no reason for a connection this side closed", async () => {
    const { source, tries, reasons, again } = controlled();
    source.start();
    try {
      tries[0]?.reject(new ClosedHere("ADE page is closing"));
      await again();
      expect(source.core.connection()).toEqual({
        state: "connecting",
        last: null,
      });
      expect(reasons).toEqual([]);
    } finally {
      source.stop();
    }
  });

  it("keeps the cause of a connection that ends while the start waits for an answer", async () => {
    const { source, tries, reasons } = controlled();
    const ended = new BridgeEnded("eof", null);
    let handlers: Parameters<Carrier["open"]>[0] | undefined;
    const client = await CoreClient.connect({
      open: async (own) => {
        handlers = own;
      },
      send: async (text) => {
        if (text.includes('"hello"'))
          handlers?.frame(JSON.stringify(fixtureWelcome));
        else handlers?.closed(ended);
      },
      close: () => {},
    });
    source.start();
    try {
      tries[0]?.resolve(client);
      await vi.waitFor(() => {
        flush();
        expect(source.core.connection().state).toBe("failed");
      });
      expect(shown(source)?.error).toBe(ended);
      expect(reasons).toEqual(["lost: Core connection ended (eof)"]);
    } finally {
      source.stop();
    }
  });

  it("says so when a connected core does not answer for 30 seconds", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    const source = createCoreSource({
      connect: () => core.connect(),
      listRepositories: async () => [],
    });
    source.start();
    try {
      await vi.advanceTimersByTimeAsync(29_900);
      expect(shown(source)).toBeNull();
      await vi.advanceTimersByTimeAsync(200);
      const error = shown(source)?.error;
      expect(error).toBeInstanceOf(CoreSilent);
      expect(startReason(error).cause).toBe("no_answer");
    } finally {
      source.stop();
    }
  });

  it("waits a minute for the core of the last time before it is a problem", async () => {
    vi.useFakeTimers();
    const reasons: string[] = [];
    const source = createCoreSource({
      connect: () => Promise.reject(previousCore),
      listRepositories: async () => [],
      recordReason: (reason) => reasons.push(reason),
    });
    source.start();
    try {
      for (let second = 0; second < 60; second += 1) {
        await vi.advanceTimersByTimeAsync(second === 0 ? 10 : 1_000);
        flush();
        expect(source.core.connection()).toEqual({
          state: "connecting",
          last: null,
          closing: true,
        });
      }
      expect(reasons).toEqual([]);
      await vi.advanceTimersByTimeAsync(2_000);
      expect(shown(source)?.error).toBe(previousCore);
      expect(reasons).toHaveLength(1);
    } finally {
      source.stop();
    }
  });

  it("opens by itself once the core of the last time has closed", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    serve(core);
    let tries = 0;
    const source = createCoreSource({
      connect: () => {
        tries += 1;
        return tries < 4 ? Promise.reject(previousCore) : core.connect();
      },
      listRepositories: async () => [],
    });
    source.start();
    try {
      await vi.advanceTimersByTimeAsync(2_500);
      flush();
      expect(source.core.connection()).toMatchObject({ closing: true });
      await vi.advanceTimersByTimeAsync(1_500);
      flush();
      expect(source.core.connection()).toEqual({ state: "live" });
      expect(tries).toBe(4);
    } finally {
      source.stop();
    }
  });

  it("waits out a long migration while the core answers, up to ten minutes", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    serve(core, "starting");
    const source = createCoreSource({
      connect: () => core.connect(),
      listRepositories: async () => [],
    });
    source.start();
    try {
      await vi.advanceTimersByTimeAsync(590_000);
      expect(shown(source)).toBeNull();
      expect(source.core.startupStore()).toMatchObject({ core: "starting" });
      await vi.advanceTimersByTimeAsync(11_500);
      expect(startReason(shown(source)?.error).cause).toBe("still_starting");
    } finally {
      source.stop();
    }
  });
});

describe("a core restarted after an update", () => {
  const own = "0.2.0-2+0123456789ab";
  const before = "0.1.0-1+ba9876543210";
  const welcome = (build: string) => ({
    ...fixtureWelcome,
    core: { ...fixtureWelcome.core, build },
  });

  /** Restarts an old core into one of `build` that keeps starting. */
  async function restarting(build = own) {
    vi.useFakeTimers();
    const old = new CoreHarness();
    serve(old);
    const next = new CoreHarness();
    serve(next, "starting");
    let replaced = false;
    const source = createCoreSource({
      connect: () =>
        replaced ? next.connect(welcome(build)) : old.connect(welcome(before)),
      listRepositories: async () => [],
      desktopBuild: async () => ({ own, development: false, sibling: own }),
      restartCore: async () => {
        replaced = true;
        old.disconnect();
      },
    });
    source.start();
    await vi.advanceTimersByTimeAsync(100);
    flush();
    expect(source.core.buildCheck()).toMatchObject({ remedy: "restart" });
    void source.core.confirmRestart();
    await vi.advanceTimersByTimeAsync(5_000);
    flush();
    expect(source.core.startupStore()).toMatchObject({ core: "starting" });
    return { source, next };
  }

  it("is waited for past the minute while it answers that it is starting", async () => {
    const { source, next } = await restarting();
    try {
      await vi.advanceTimersByTimeAsync(300_000);
      flush();
      expect(source.core.restart()).toEqual({ step: "restarting" });
      serve(next);
      await vi.advanceTimersByTimeAsync(2_000);
      flush();
      expect(source.core.restart()).toEqual({ step: "idle" });
      expect(source.core.connection()).toEqual({ state: "live" });
    } finally {
      source.stop();
    }
  });

  it("does not count an answer of another build as the new core's", async () => {
    const { source } = await restarting(before);
    try {
      expect(source.core.restart()).toEqual({ step: "restarting" });
      await vi.advanceTimersByTimeAsync(60_000);
      flush();
      const restart = source.core.restart();
      expect(restart.step === "failed" && restart.error).toMatchObject({
        reason: "timeout",
      });
    } finally {
      source.stop();
    }
  });

  it("gives its reason after ten minutes of starting", async () => {
    const { source } = await restarting();
    try {
      await vi.advanceTimersByTimeAsync(590_000);
      flush();
      expect(source.core.restart()).toEqual({ step: "restarting" });
      await vi.advanceTimersByTimeAsync(12_000);
      expect(startReason(shown(source)?.error).cause).toBe("still_starting");
      expect(source.core.restart()).toEqual({ step: "idle" });
    } finally {
      source.stop();
    }
  });

  it("gives its reason at once when it ends while starting", async () => {
    const { source, next } = await restarting();
    try {
      next.emit(
        JSON.stringify({
          t: "bye",
          code: "shutting_down",
          message: "x",
          details: {},
          reconnect_after_ms: null,
        }),
      );
      await vi.advanceTimersByTimeAsync(1_500);
      expect(shown(source)?.error).toBeInstanceOf(CoreBye);
      expect(source.core.restart()).toEqual({ step: "idle" });
    } finally {
      source.stop();
    }
  });
});

describe("the bounds of one connection", () => {
  function carrier(openMs: number | null, welcome: boolean): Carrier {
    let frame: ((message: string) => void) | undefined;
    return {
      openBoundMs: 60_000,
      open: (handlers) =>
        new Promise((resolve) => {
          frame = handlers.frame;
          if (openMs !== null) setTimeout(resolve, openMs);
        }),
      send: async () => {
        if (welcome) frame?.(JSON.stringify(fixtureWelcome));
      },
      close: () => undefined,
    };
  }

  it("lets the desktop's bridge use its own limits", async () => {
    vi.useFakeTimers();
    const connected = CoreClient.connect(carrier(50_000, true));
    await vi.advanceTimersByTimeAsync(50_000);
    expect((await connected).welcome).toEqual(fixtureWelcome);
  });

  it.each([
    ["an open that never ends", null, 60_000, "Opening the core timed out"],
    ["a core without a welcome", 20_000, 35_000, "Core welcome timed out"],
  ] as const)("ends %s", async (_name, openMs, boundMs, message) => {
    vi.useFakeTimers();
    let failure: unknown;
    void CoreClient.connect(carrier(openMs, false)).catch(
      (error: unknown) => (failure = error),
    );
    await vi.advanceTimersByTimeAsync(boundMs - 1);
    expect(failure).toBeUndefined();
    await vi.advanceTimersByTimeAsync(1);
    expect(failure).toBeInstanceOf(CoreSilent);
    expect(failure).toMatchObject({ message });
  });
});

it.each([
  [exited, "exited"],
  [new BridgeError("core_unreachable", "x", "a newer cause"), "unknown"],
  [new BridgeError("core_unreachable", "x"), "unknown"],
  [new BridgeError("connection_closed", "x"), "lost"],
  [new BridgeEnded("eof", null), "lost"],
  [
    new CoreBye({
      t: "bye",
      code: "shutting_down",
      message: "x",
      reconnect_after_ms: null,
      details: {},
    }),
    "stopped",
  ],
  [
    new CoreBye({
      t: "bye",
      code: "unsupported_version",
      message: "x",
      reconnect_after_ms: null,
      details: {},
    }),
    "other_version",
  ],
  [new CoreNotReady("starting"), "still_starting"],
  [new Error("Core WebSocket closed (1006)"), "unknown"],
])("tells the cause of %s", (error, cause) => {
  expect(startReason(error).cause).toBe(cause);
});
