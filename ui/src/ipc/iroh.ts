import type { CarrierHandlers, HandoffCarrier } from "./carriers";
import { PREFACE_LIMIT, utf8 } from "./wire";

type PhoneStream = {
  send_frame(body: Uint8Array, maxBytes: number): Promise<void>;
  receive_frame(maxBytes: number): Promise<Uint8Array>;
  close(): void;
};

type PhoneEndpoint = {
  connect(endpoint: string): Promise<PhoneStream>;
  /** Not in a wasm published before ADE-676. */
  relay_lost?(): Promise<void>;
  /** Not in a wasm published before ADE-676 either. */
  abandon?(): void;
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
  return (wasm ??= import(/* @vite-ignore */ glue)
    .then(async (module: PhoneWasm) => {
      await module.default();
      return module;
    })
    .catch((error: unknown) => {
      wasm = undefined;
      throw error;
    }));
}

export type RemoteCore = { endpoint: string; relay: string };

export interface PhoneCarrier extends HandoffCarrier {
  /** Connects ahead of `open`, which then uses this connection. */
  dial(): Promise<void>;
  /**
   * Tells once that the connection has ended or that its socket to the relay is
   * gone, before the receiver of `open` hears of it. Undefined where the wasm,
   * which is published apart from the apps, is older than this: it cannot tell,
   * and its dropped dial would silence the connection beside it (ADE-676).
   */
  onLost(listener: () => void): (() => void) | undefined;
  /**
   * Ends a connection that another one has replaced, without a farewell to the
   * core. With an older wasm it is `close`.
   */
  abandon(): void;
}

/** Local IPC framing (core-ipc 2.2) over one ordered QUIC stream. */
export function irohCarrier(core: RemoteCore, key: Uint8Array): PhoneCarrier {
  const decoder = new TextDecoder("utf-8", { fatal: true });
  let endpoint: PhoneEndpoint | undefined;
  let stream: PhoneStream | undefined;
  let handlers: CarrierHandlers | undefined;
  let dialled: Promise<void> | undefined;
  let relayLost: Promise<void> | undefined;
  const losses = new Set<() => void>();
  let closed = false;
  let frameLimit = PREFACE_LIMIT + 1;

  function lost() {
    const listeners = [...losses];
    losses.clear();
    for (const listener of listeners) listener();
  }

  async function connect() {
    const module = await loadWasm();
    if (closed) return;
    const bound = await module.PhoneEndpoint.bind(core.relay, key);
    if (closed) {
      bound.close();
      return;
    }
    endpoint = bound;
    const connection = await endpoint.connect(core.endpoint);
    if (closed) {
      connection.close();
      return;
    }
    stream = connection;
  }

  const dial = () => (dialled ??= connect());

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
      lost();
      handlers?.closed(
        error instanceof Error ? error : new Error("ADE stream closed"),
      );
    }
  }

  function end(farewell: boolean) {
    if (closed) return;
    closed = true;
    handlers = undefined;
    losses.clear();
    stream?.close();
    if (!farewell && endpoint?.abandon) endpoint.abandon();
    else endpoint?.close();
    stream = undefined;
    endpoint = undefined;
  }

  return {
    dial,
    onLost(listener) {
      if (!endpoint?.relay_lost) return undefined;
      losses.add(listener);
      // One question at a time, however often the page asks.
      relayLost ??= endpoint.relay_lost().then(() => {
        relayLost = undefined;
        lost();
      });
      return () => {
        losses.delete(listener);
      };
    },
    async open(receiver) {
      await dial();
      if (closed || !stream) return;
      handlers = receiver;
      void receive(stream);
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
    close: () => end(true),
    abandon: () => end(false),
  };
}
