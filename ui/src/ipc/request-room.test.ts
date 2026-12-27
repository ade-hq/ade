import { afterEach, describe, expect, it, vi } from "vitest";
import { describeError } from "../core/errors";
import { strings } from "../strings";
import { TerminalAttachment } from "../terminal/attachment";
import { createPacer, pollRead } from "../usage/refresh";
import {
  CoreClient,
  CoreSilent,
  prepareOperation,
  type RequestProblem,
} from "./client";
import type { CarrierHandlers } from "./carriers";
import { fixtureTerminalId, fixtureWelcome } from "./fake/core";
import { CoreHarness, type Request } from "./fake/harness";
import type { ClientFrame, Result } from "./wire";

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

  it("admits two queued presses at full capacity in submission order", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    const client = await core.connect();
    holdList(client);
    const one = client.request("project.run.show", { project_id: "p1" });
    const two = client.request("project.run.show", { project_id: "p2" });
    await tick();
    expect(core.requests).toHaveLength(limit);
    core.reply(core.requests[0]!, { terminals: [] });
    await tick();
    expect(core.requests).toHaveLength(limit + 1);
    expect(core.requests[limit]?.args).toEqual({ project_id: "p1" });
    core.reply(core.requests[limit]!, { run: null, binding: null });
    await one;
    await tick();
    expect(core.requests).toHaveLength(limit + 2);
    expect(core.requests[limit + 1]?.args).toEqual({ project_id: "p2" });
    core.reply(core.requests[limit + 1]!, { run: null, binding: null });
    await two;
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

  it("uses a late merge check and leaves a different reader free to finish", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    const client = await core.connect();
    const shown = vi.fn();
    const failed = vi.fn();
    const reads = createPacer(0, async () => {
      await client
        .request(
          "merge.check",
          { project_id: "p1", task_ids: ["t1"] },
          undefined,
          { background: true },
        )
        .then(shown, failed);
    });
    const first = reads.poke();
    await tick();
    const followingEvent = reads.poke();
    await tick(120_000);
    expect(
      failed,
      "merge.check stays pending while the core works",
    ).not.toHaveBeenCalled();
    expect(shown).not.toHaveBeenCalled();
    expect(core.requests).toHaveLength(1);

    const independent = client.request("terminal.list", {}, undefined, {
      background: true,
    });
    await tick();
    expect(core.requests[1]?.op).toBe("terminal.list");
    core.reply(core.requests[1]!, { terminals: [] });
    await expect(independent).resolves.toEqual({ terminals: [] });

    const answer: Result<"merge.check"> = {
      check: {
        project_id: "p1",
        target: null,
        target_head: null,
        integration_head: null,
        ready: true,
        items: [],
        members: [],
        at: fixtureWelcome.core.started_at,
      },
    };
    core.reply(core.requests[0]!, answer);
    await first;
    await tick();
    expect(shown).toHaveBeenCalledExactlyOnceWith(answer);
    expect(core.requests.map(({ op }) => op)).toEqual([
      "merge.check",
      "terminal.list",
      "merge.check",
    ]);
    core.reply(core.requests[2]!, answer);
    await followingEvent;
    expect(shown).toHaveBeenCalledTimes(2);
    client.close();
  });

  it.each(["open", "closed"] as const)(
    "warns about a slow terminal attach and handles its late stream when the tab is %s",
    async (view) => {
      vi.useFakeTimers();
      const core = new CoreHarness();
      const client = await core.connect();
      const status = vi.fn();
      const reset = vi.fn();
      const terminal = new TerminalAttachment(
        fixtureTerminalId,
        { reset, resize: vi.fn(), write: (_bytes, done) => done() },
        status,
      );
      const opening = terminal.attach(client);
      await tick();
      const request = core.requests[0]!;
      expect(request.op).toBe("terminal.attach");
      await tick(30_000);
      expect(status).toHaveBeenLastCalledWith("error", expect.any(CoreSilent));
      expect(describeError(status.mock.lastCall?.[1], true).text).toBe(
        strings.core.noCore.desktop.no_answer[0],
      );
      expect(reset).not.toHaveBeenCalled();

      if (view === "closed") {
        terminal.dispose();
        await opening;
      }
      const stream = 1;
      core.reply(request, {
        stream,
        mode: "control",
        mode_used: "snapshot",
        output_epoch: fixtureWelcome.core.instance_id,
        size: { cols: 32, rows: 14 },
        state: "running",
        generation: 1,
        seq_head: 0,
      } satisfies Result<"terminal.attach">);
      if (view === "closed") {
        await tick();
        expect(core.requests[1]).toMatchObject({
          op: "terminal.detach",
          args: { stream },
        });
        core.reply(core.requests[1]!, { stream });
        expect(reset).not.toHaveBeenCalled();
        expect(status).toHaveBeenLastCalledWith("detached");
      } else {
        core.frame({
          t: "evt",
          stream,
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
        await opening;
        await tick();
        expect(reset).toHaveBeenCalledOnce();
        expect(status).toHaveBeenLastCalledWith("attached");
        expect(core.requests).toHaveLength(1);
        terminal.dispose();
      }
      client.close();
    },
  );

  it("ends a background wait for room without sending the delayed read", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    const core = new CoreHarness();
    const client = await core.connect();
    holdList(client);
    const problem = client
      .request("project.run.show", { project_id: "p1" }, undefined, {
        background: true,
      })
      .catch((error: unknown) => error);
    await tick();
    await tick(30_000);
    await expect(problem).resolves.toBeInstanceOf(CoreSilent);
    for (const request of core.requests) core.reply(request, { terminals: [] });
    await tick();
    expect(core.requests).toHaveLength(limit);
    client.close();
  });

  it("checks for a place when the last retry pause ends", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
    const core = new CoreHarness();
    const client = await core.connect();
    holdList(client);
    const read = client
      .request("project.run.show", { project_id: "p1" }, undefined, {
        background: true,
      })
      .catch((error: unknown) => error);
    await tick(25_000);
    for (const request of core.requests.slice(0, 9))
      core.reply(request, { terminals: [] });
    await tick(5_000);
    expect(core.requests, "the last wait checks for free room").toHaveLength(
      limit + 1,
    );
    core.reply(core.requests[limit]!, { run: null, binding: null });
    await expect(read).resolves.toMatchObject({ run: null });
    client.close();
  });

  it.each([
    { admitted: true, retryable: true },
    { admitted: false, retryable: false },
  ])(
    "does not retry a refusal with admitted=$admitted and retryable=$retryable",
    async (outcome) => {
      vi.useFakeTimers();
      const core = new CoreHarness();
      const client = await core.connect();
      const read = client.request("terminal.list", {}, undefined, {
        read: true,
      });
      const refusal = expect(read).rejects.toMatchObject({
        code: "too_many_requests",
      });
      await tick();
      core.refuse(core.requests[0]!, {
        code: "too_many_requests",
        details: { limit },
        message: "Too many requests",
        ...outcome,
      });
      await refusal;
      await tick(30_000);
      expect(core.requests).toHaveLength(1);
      client.close();
    },
  );

  it("skips repeated poll ticks while a read is still waiting and resumes on the next tick", async () => {
    vi.useFakeTimers();
    const core = new CoreHarness();
    const client = await core.connect();
    const applied = vi.fn();
    const stop = pollRead(2000, (signal) =>
      client
        .request("terminal.list", {}, undefined, { background: true, signal })
        .then(applied),
    );
    await tick(20_000);
    expect(
      core.requests,
      "only one poll while its answer is held",
    ).toHaveLength(1);
    core.reply(core.requests[0]!, { terminals: [] });
    await tick(2000);
    expect(applied).toHaveBeenCalledOnce();
    expect(core.requests).toHaveLength(2);
    stop();
    await tick(20_000);
    expect(core.requests).toHaveLength(2);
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
