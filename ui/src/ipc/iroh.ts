import type { CarrierHandlers, HandoffCarrier } from "./carriers";
import { mark } from "./client";
import { PREFACE_LIMIT, utf8 } from "./wire";

type PhoneStream = {
  send_frame(body: Uint8Array, maxBytes: number): Promise<void>;
  receive_frame(maxBytes: number): Promise<Uint8Array>;
  close(): void;
};

type PhoneEndpoint = {
  connect(endpoint: string): Promise<PhoneStream>;
  close(): void;
};

type PhoneWasm = {
  default(): Promise<unknown>;
  PhoneEndpoint: {
    bind(relay: string, key: Uint8Array): Promise<PhoneEndpoint>;
  };
};

let wasm: Promise<PhoneWasm> | undefined;

export function loadWasm(): Promise<PhoneWasm> {
  const glue = "/ade_phone.js";
  if (!wasm) mark("wasm asked");
  return (wasm ??= import(/* @vite-ignore */ glue)
    .then(async (module: PhoneWasm) => {
      await module.default();
      mark("wasm ready");
      return module;
    })
    .catch((error: unknown) => {
      wasm = undefined;
      throw error;
    }));
}

export type RemoteCore = { endpoint: string; relay: string };

/** Local IPC framing (core-ipc 2.2) over one ordered QUIC stream. */
export function irohCarrier(core: RemoteCore, key: Uint8Array): HandoffCarrier {
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let endpoint: PhoneEndpoint | undefined;
  let stream: PhoneStream | undefined;
  let handlers: CarrierHandlers | undefined;
  let closed = false;
  let frameLimit = PREFACE_LIMIT + 1;

  async function receive(connection: PhoneStream) {
    try {
      while (!closed) {
        const frame = await connection.receive_frame(frameLimit);
        if (!handlers) return;
        const payload = frame.subarray(1);
        if (frame[0] === 0) handlers.frame(decoder.decode(payload));
        else if (frame[0] === 1) handlers.frame(payload);
        else throw new Error("Invalid ADE frame type");
      }
    } catch (error) {
      handlers?.closed(
        error instanceof Error ? error : new Error("ADE stream closed"),
      );
    }
  }

  return {
    async open(receiver) {
      const module = await loadWasm();
      if (closed) return;
      mark("dialled");
      const bound = await module.PhoneEndpoint.bind(core.relay, key);
      if (closed) {
        bound.close();
        return;
      }
      endpoint = bound;
      const connection = await endpoint.connect(core.endpoint);
      mark("stream open");
      if (closed) {
        connection.close();
        return;
      }
      stream = connection;
      handlers = receiver;
      void receive(connection);
    },
    handoff(receiver) {
      if (!stream || closed) throw new Error("ADE stream is closed");
      handlers = receiver;
    },
    async send(text) {
      if (!stream || closed) throw new Error("ADE stream is closed");
      const payload = utf8.encode(text);
      const frame = new Uint8Array(payload.length + 1);
      frame.set(payload, 1);
      await stream.send_frame(frame, frameLimit);
    },
    setFrameLimit(maxPayloadBytes) {
      if (maxPayloadBytes >= 0xffff_ffff)
        throw new Error("Invalid ADE frame limit");
      frameLimit = maxPayloadBytes + 1;
    },
    close() {
      if (closed) return;
      closed = true;
      handlers = undefined;
      stream?.close();
      endpoint?.close();
      stream = undefined;
      endpoint = undefined;
    },
  };
}
