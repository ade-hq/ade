import { beforeEach, describe, expect, it, vi } from "vitest";

const tauri = vi.hoisted(() => ({
  invoke: vi.fn<(cmd: string, args?: unknown, options?: unknown) => unknown>(),
  channels: [] as { onmessage: (message: unknown) => void }[],
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: tauri.invoke,
  Channel: class {
    constructor(readonly onmessage: (message: unknown) => void) {
      tauri.channels.push(this);
    }
  },
}));

import {
  BridgeEnded,
  BridgeError,
  bridgeCarrier,
  tauriBridge,
  type TauriBridge,
} from "./carriers";
import { base64, utf8 } from "./wire";

type Message = ArrayBuffer | Uint8Array | string;

function fakeBridge() {
  let deliver: ((message: Message) => void) | undefined;
  const sent: Uint8Array[] = [];
  const closed: number[] = [];
  const bridge: TauriBridge<number> = {
    async open(channel) {
      deliver = channel;
      return { conn: 7 };
    },
    async send(conn, body) {
      expect(conn).toBe(7);
      sent.push(body);
    },
    async close(conn) {
      closed.push(conn);
    },
  };
  return {
    bridge,
    sent,
    closed,
    deliver: (message: Message) => deliver?.(message),
  };
}

function message(type: number, payload: Uint8Array | string): ArrayBuffer {
  const body = typeof payload === "string" ? utf8.encode(payload) : payload;
  const bytes = new Uint8Array(body.length + 1);
  bytes[0] = type;
  bytes.set(body, 1);
  return bytes.buffer;
}

async function opened() {
  const fake = fakeBridge();
  const frames: (string | Uint8Array)[] = [];
  const closures: Error[] = [];
  const carrier = bridgeCarrier(fake.bridge);
  await carrier.open({
    frame: (frame) => frames.push(frame),
    closed: (error) => closures.push(error),
  });
  return { ...fake, carrier, frames, closures };
}

describe("bridge carrier framing", () => {
  it("delivers 0x00 as JSON text and 0x01 as a binary data frame", async () => {
    const { deliver, frames, closures } = await opened();
    deliver(message(0x00, '{"t":"welcome"}'));
    deliver(message(0x01, new Uint8Array([1, 0, 0, 0, 9])));
    deliver(new Uint8Array(message(0x00, '{"t":"res"}')));
    deliver(base64(new Uint8Array(message(0x00, '{"t":"evt"}'))));
    expect(frames).toEqual([
      '{"t":"welcome"}',
      new Uint8Array([1, 0, 0, 0, 9]),
      '{"t":"res"}',
      '{"t":"evt"}',
    ]);
    expect(closures).toEqual([]);
  });

  it("ends at 0xFF with the bridge's reason and ignores anything after it", async () => {
    const { deliver, frames, closures, carrier } = await opened();
    deliver(message(0xff, '{"reason":"error","detail":"broken pipe"}'));
    deliver(message(0x00, '{"t":"res"}'));
    expect(frames).toEqual([]);
    expect(closures).toHaveLength(1);
    const [end] = closures;
    expect(end).toBeInstanceOf(BridgeEnded);
    expect(end).toMatchObject({ reason: "error", detail: "broken pipe" });
    await expect(carrier.send("{}")).rejects.toThrow("closed");
  });

  it("reads an end of stream without detail", async () => {
    const { deliver, closures } = await opened();
    deliver(message(0xff, '{"reason":"eof","detail":null}'));
    expect(closures[0]).toMatchObject({ reason: "eof", detail: null });
  });

  it.each([
    ["an unknown type byte", message(0x02, "{}")],
    ["invalid UTF-8 in a text frame", message(0x00, new Uint8Array([0xff]))],
    ["an end message that is not JSON", message(0xff, "eof")],
  ])("closes on %s", async (_name, bad) => {
    const { deliver, frames, closures } = await opened();
    deliver(bad);
    deliver(message(0x00, "{}"));
    expect(frames).toEqual([]);
    expect(closures).toHaveLength(1);
    expect(closures[0]).not.toBeInstanceOf(BridgeEnded);
  });

  it("sends each request as 0x00 and the UTF-8 JSON", async () => {
    const { carrier, sent } = await opened();
    await carrier.send('{"t":"req","op":"проект"}');
    expect(sent).toHaveLength(1);
    const [body] = sent;
    expect(body?.[0]).toBe(0x00);
    expect(new TextDecoder().decode(body?.subarray(1))).toBe(
      '{"t":"req","op":"проект"}',
    );
  });

  it("closes its connection once and drops messages after its own close", async () => {
    const { carrier, closed, deliver, frames } = await opened();
    carrier.close();
    deliver(message(0x00, "{}"));
    expect(closed).toEqual([7]);
    expect(frames).toEqual([]);
    await expect(carrier.send("{}")).rejects.toThrow("closed");
  });
});

describe("Tauri bridge commands", () => {
  beforeEach(() => {
    tauri.invoke.mockReset();
    tauri.channels.length = 0;
  });

  it("opens with a channel, sends raw bodies with the connection header, and closes", async () => {
    tauri.invoke.mockImplementation(async (command) =>
      command === "core_open" ? { conn: 4 } : undefined,
    );
    const bridge = tauriBridge();
    const delivered: unknown[] = [];
    await expect(
      bridge.open((value) => delivered.push(value)),
    ).resolves.toEqual({ conn: 4 });
    expect(tauri.invoke).toHaveBeenCalledWith("core_open", {
      channel: tauri.channels[0],
    });
    tauri.channels[0]?.onmessage("payload");
    expect(delivered).toEqual(["payload"]);

    const body = new Uint8Array([0, 123, 125]);
    await bridge.send(4, body);
    expect(tauri.invoke).toHaveBeenCalledWith("core_send", body, {
      headers: { "ade-conn": "4" },
    });
    await bridge.close(4);
    expect(tauri.invoke).toHaveBeenLastCalledWith("core_close", { conn: 4 });
  });

  it("turns the bridge's {code, detail} into a BridgeError", async () => {
    tauri.invoke.mockRejectedValue({
      code: "core_unreachable",
      detail: "the endpoint did not appear in 10 s",
    });
    const bridge = tauriBridge();
    const failure = bridge.open(() => undefined);
    await expect(failure).rejects.toBeInstanceOf(BridgeError);
    await expect(failure).rejects.toMatchObject({
      code: "core_unreachable",
      detail: "the endpoint did not appear in 10 s",
    });
    await expect(bridge.send(1, new Uint8Array([0]))).rejects.toMatchObject({
      code: "core_unreachable",
    });
  });
});
