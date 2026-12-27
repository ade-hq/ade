import { afterEach, describe, expect, it, vi } from "vitest";
import { describeError } from "../core/errors";
import { strings } from "../strings";
import { TerminalAttachment } from "../terminal/attachment";
import { createPacer } from "../usage/refresh";
import {
  CoreClient,
  CoreSilent,
  prepareOperation,
  type RequestProblem,
} from "./client";
import type { CarrierHandlers } from "./carriers";
import { fixtureTerminalId, fixtureWelcome } from "./fake/core";
import { CoreHarness, type Request } from "./fake/harness";
import type { ClientFrame } from "./wire";

const limit = fixtureWelcome.limits.max_inflight;

function holdList(client: CoreClient) {
  for (let index = 0; index < limit; index++) {
    void client.request("terminal.list", {}).catch(() => undefined);
  }
}

async function tick(ms = 0) {
  await vi.advanceTimersByTimeAsync(ms);
}

describe("request room", () => {
  afterEach(() => vi.useRealTimers());

  it("ends a foreground wait at its own deadline and leaves it safe to retry", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    const client = await core.connect();
    holdList(client);
    const waiting = client
      .request("terminal.list", {})
      .catch((error: unknown) => error);
    await tick(29_999);
    expect(core.requests).toHaveLength(limit);
    await tick(1);
    const problem = await waiting;
    expect(problem).toBeInstanceOf(CoreSilent);
    expect(describeError(problem, true)).toEqual({
      text: strings.core.noCore.desktop.no_answer[0],
      detail: null,
    });

    const first = core.requests[0]!;
    core.reply(first, { terminals: [] });
    await tick();
    expect(core.requests).toHaveLength(limit);
    const retry = client.request("terminal.list", {});
    await tick();
    expect(core.requests).toHaveLength(limit + 1);
    core.reply(core.requests[limit]!, { terminals: [] });
    await expect(retry).resolves.toEqual({ terminals: [] });
    client.close();
  });

  it("takes an attach out of the admission queue when its terminal tab closes", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    const client = await core.connect();
    holdList(client);
    const status = vi.fn();
    const terminal = new TerminalAttachment(
      fixtureTerminalId,
      { reset: vi.fn(), resize: vi.fn(), write: (_bytes, done) => done() },
      status,
    );
    const opening = terminal.attach(client);
    await tick();
    expect(core.requests).toHaveLength(limit);
    expect(status).toHaveBeenLastCalledWith("attaching");
    terminal.dispose();
    // Free a place immediately. Cleanup cannot wait for the async input drain.
    core.reply(core.requests[0]!, { terminals: [] });
    await opening;
    await tick();
    expect(core.requests).toHaveLength(limit);
    expect(status).toHaveBeenLastCalledWith("detached");
    client.close();
  });

  it("reserves room for a press even if one background reader has no pacer", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    const client = await core.connect();
    for (let index = 0; index < limit * 2; index++) {
      void client
        .request("terminal.list", {}, undefined, { background: true })
        .catch(() => undefined);
    }
    const pressed = client.request("project.run.show", { project_id: "p1" });
    await tick();
    const request = core.requests.find(({ op }) => op === "project.run.show");
    expect(request, "the button's request reached the core").toBeDefined();
    expect(
      core.requests.filter(({ op }) => op === "terminal.list"),
    ).toHaveLength(limit - 8);
    core.reply(request!, { binding: null, run: null });
    await expect(pressed).resolves.toMatchObject({ run: null });
    client.close();
    await tick(100);
  });

  it("runs the trailing read after a silent reply and keeps counting the old wire request", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    const client = await core.connect();
    const shown: number[] = [];
    const errors: unknown[] = [];
    const reads = createPacer(0, async () => {
      try {
        const { terminals } = await client.request(
          "terminal.list",
          {},
          undefined,
          { background: true },
        );
        shown.push(terminals.length);
      } catch (error) {
        errors.push(error);
      }
    });
    const first = reads.poke();
    await tick();
    const followingEvent = reads.poke();
    await tick(29_999);
    expect(core.requests).toHaveLength(1);
    await tick(1);
    await first;
    expect(errors).toEqual([expect.any(CoreSilent)]);
    expect(core.requests).toHaveLength(2);
    core.reply(core.requests[1]!, { terminals: [] });
    await followingEvent;
    expect(shown).toEqual([0]);
    holdList(client);
    await tick();
    expect(core.requests).toHaveLength(limit + 1);
    core.reply(core.requests[0]!, { terminals: [{ id: fixtureTerminalId }] });
    await tick();
    expect(core.requests).toHaveLength(limit + 2);
    expect(shown).toEqual([0]);
    client.close();
  });

  it("retries a read refused for room before admission and keeps the UI awaiting an answer", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    const client = await core.connect();
    const finished = vi.fn();
    const asked = client
      .request("terminal.list", {}, undefined, { read: true })
      .then(finished);
    await tick();
    core.refuse(core.requests[0]!, {
      code: "too_many_requests",
      admitted: false,
      retryable: true,
      details: { limit },
      message: "Too many requests",
    });
    await tick(99);
    expect(core.requests).toHaveLength(1);
    expect(finished).not.toHaveBeenCalled();
    await tick(1);
    expect(core.requests).toHaveLength(2);
    core.reply(core.requests[1]!, { terminals: [] });
    await asked;
    expect(finished).toHaveBeenCalledExactlyOnceWith({ terminals: [] });
    client.close();
  });

  it("does not repeat an ordered mutation even when the core refuses it for room", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    const client = await core.connect();
    holdList(client);
    const closed = prepareOperation("terminal.close", {
      terminal_id: fixtureTerminalId,
    });
    const pressed = closed.attempt(client).catch((error: unknown) => error);
    await tick();
    expect(core.requests).toHaveLength(limit);
    core.reply(core.requests[0]!, { terminals: [] });
    await tick();
    expect(core.requests).toHaveLength(limit + 1);
    core.refuse(core.requests[limit]!, {
      code: "too_many_requests",
      admitted: false,
      retryable: true,
      details: { limit },
      message: "Too many requests",
    });
    await expect(pressed).resolves.toMatchObject({ code: "too_many_requests" });
    await tick(30_000);
    expect(
      core.requests.filter(({ op }) => op === "terminal.close"),
    ).toHaveLength(1);
    client.close();
  });

  it("reports occupants once at 48 and suppresses another wave inside a minute", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    const requests: Request[] = [];
    const reports: RequestProblem[] = [];
    let callbacks: CarrierHandlers | undefined;
    const frame = (value: object) => callbacks?.frame(JSON.stringify(value));
    const client = await CoreClient.connect(
      {
        open: async (handlers) => {
          callbacks = handlers;
        },
        close: () => {
          callbacks = undefined;
        },
        send: async (body) => {
          const message = JSON.parse(body) as ClientFrame;
          if (message.t === "hello") frame(fixtureWelcome);
          else if (message.t === "req") requests.push(message);
        },
      },
      undefined,
      undefined,
      (problem) => reports.push(problem),
    );
    const wave = async () => {
      const reads = Array.from({ length: 32 }, () =>
        client.request("terminal.list", {}),
      );
      await tick(20);
      const more = Array.from({ length: 16 }, () =>
        client.request("project.run.show", { project_id: "p1" }),
      );
      await tick();
      for (const { id } of requests.splice(0))
        frame({ t: "res", id, ev: 0, ok: true, result: {} });
      await Promise.all([...reads, ...more]);
    };
    await wave();
    expect(reports).toEqual([
      {
        kind: "request_pressure",
        operation: "project.run.show",
        pending: 48,
        occupants: [
          { operation: "terminal.list", count: 32, oldestMs: 20 },
          { operation: "project.run.show", count: 16, oldestMs: 0 },
        ],
      },
    ]);
    await wave();
    expect(reports).toHaveLength(1);
    await tick(60_000);
    await wave();
    expect(reports).toHaveLength(2);
    client.close();
  });
});
