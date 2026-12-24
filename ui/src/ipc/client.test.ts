import { describe, expect, it, vi } from "vitest";
import {
  ClosedHere,
  CoreClient,
  prepareOperation,
  RequestLost,
} from "./client";
import { bridgeCarrier } from "./carriers";
import { CoreHarness } from "./fake/harness";
import { fixtureTerminalId, fixtureWelcome } from "./fake/core";
import { base64, utf8 } from "./wire";

describe("IPC requests", () => {
  it("reuses the original UUIDv7 and argument values after an ambiguous disconnect", async () => {
    const first = new CoreHarness();
    const original = await first.connect();
    first.onRequest = () => first.disconnect();
    const args = { terminal_id: fixtureTerminalId, grace_ms: 3000 };
    const close = prepareOperation("terminal.close", args);
    await expect(close.attempt(original)).rejects.toThrow(
      "Connection interrupted",
    );

    args.grace_ms = 0;
    const second = new CoreHarness();
    const connection = await second.connect();
    second.onRequest = (request) =>
      second.reply(request, { outcome: "graceful" });
    await expect(close.attempt(connection)).resolves.toMatchObject({
      outcome: "graceful",
    });
    expect(first.requests[0]?.op_id).toMatch(
      /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/,
    );
    expect(second.requests[0]).toMatchObject({
      op_id: first.requests[0]?.op_id,
      op: "terminal.close",
      args: { terminal_id: fixtureTerminalId, grace_ms: 3000 },
    });
    connection.close();
  });

  it("matches out-of-order replies and retains the core's error flags", async () => {
    const core = new CoreHarness();
    const client = await core.connect();
    const one = client.request("terminal.list", {});
    const two = client.request("terminal.detach", { stream: 5 });
    const failure = expect(two).rejects.toMatchObject({
      code: "stream_not_found",
      payload: { retryable: true, admitted: false },
    });
    await vi.waitFor(() => expect(core.requests).toHaveLength(2));
    const [a, b] = core.requests;
    if (!a || !b) throw new Error("Missing requests");
    expect(a.id).not.toBe(b.id);
    core.refuse(b, {
      code: "stream_not_found",
      message: "gone",
      retryable: true,
      admitted: false,
      details: {},
    });
    core.reply(a, { terminals: [] });
    await failure;
    await expect(one).resolves.toEqual({ terminals: [] });
    client.close();
  });

  it("tells a request cut on its way from one that never went out", async () => {
    const core = new CoreHarness();
    const client = await core.connect();
    const ask = () =>
      client.request("terminal.list", {}).catch((error: unknown) => error);
    const sent = ask();
    await vi.waitFor(() => expect(core.requests).toHaveLength(1));
    const waiting = ask();
    client.close();
    for (const [asked, cut] of [
      [sent, true],
      [waiting, false],
      [ask(), false],
    ] as const) {
      const error = await asked;
      expect(error).toBeInstanceOf(ClosedHere);
      expect(error).toMatchObject({ cut });
    }
    expect(core.requests).toHaveLength(1);
  });

  it("tells them apart when the socket ends, and its listeners get the end itself", async () => {
    const core = new CoreHarness();
    const client = await core.connect();
    const ended = vi.fn();
    client.onClose(ended);
    const ask = () =>
      client.request("terminal.list", {}).catch((error: unknown) => error);
    const sent = ask();
    await vi.waitFor(() => expect(core.requests).toHaveLength(1));
    const waiting = ask();
    core.disconnect();
    for (const [asked, cut] of [
      [sent, true],
      [waiting, false],
      [ask(), false],
    ] as const) {
      const error = await asked;
      expect(error).toBeInstanceOf(RequestLost);
      expect(error).toMatchObject({ message: "Connection interrupted", cut });
    }
    expect(ended).toHaveBeenCalledOnce();
    expect(ended.mock.calls[0]?.[0]).not.toBeInstanceOf(RequestLost);

    // The carrier had it, so a send that fails says nothing about the core.
    const broken = new CoreHarness();
    const next = await broken.connect();
    broken.onRequest = () => {
      throw new Error("pipe closed");
    };
    const failed: unknown = await next
      .request("terminal.list", {})
      .catch((error: unknown) => error);
    expect(failed).toBeInstanceOf(RequestLost);
    expect(failed).toMatchObject({ message: "pipe closed", cut: true });
  });

  it("serializes bridge sends and accepts the base64 channel binding", async () => {
    let inbound: ((body: string) => void) | undefined;
    let release: (() => void) | undefined;
    const sent: string[] = [];
    const carrier = bridgeCarrier<number>({
      async open(channel) {
        inbound = channel;
        return { conn: 3 };
      },
      async send(conn, body) {
        expect(conn).toBe(3);
        expect(body[0]).toBe(0);
        sent.push(new TextDecoder().decode(body.subarray(1)));
        if (sent.length === 1) {
          inbound?.(base64(utf8.encode("\0" + JSON.stringify(fixtureWelcome))));
        } else if (sent.length === 2) {
          await new Promise<void>((resolve) => {
            release = resolve;
          });
        }
      },
      async close() {},
    });
    const client = await CoreClient.connect(carrier);
    const a = client.ack({ stream: 1, snap: 1, seq: 10 });
    const b = client.ack({ stream: 1, snap: 1, seq: 20 });
    await vi.waitFor(() => expect(release).toBeDefined());
    expect(sent).toHaveLength(2);
    release?.();
    await Promise.all([a, b]);
    expect(sent).toHaveLength(3);
    expect(JSON.parse(sent[2] ?? "")).toMatchObject({ args: { seq: 20 } });
    client.close();
  });
});
