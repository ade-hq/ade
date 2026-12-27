import { Channel, invoke } from "@tauri-apps/api/core";
import { fromBase64, utf8 } from "./wire";

export type Incoming = string | Uint8Array;
export type CarrierHandlers = {
  frame: (message: Incoming) => void;
  closed: (error: Error) => void;
};

/** Each carrier instance owns one ordered connection. */
export interface Carrier {
  open(handlers: CarrierHandlers): Promise<void>;
  send(text: string): Promise<void>;
  setFrameLimit?(maxPayloadBytes: number): void;
  /** How long `open` alone may take, where that is work of its own. */
  readonly openBoundMs?: number;
  close(): void;
}

export interface HandoffCarrier extends Carrier {
  handoff(handlers: CarrierHandlers): void;
}

export function webSocketCarrier(url: string | URL): Carrier {
  const subprotocol = "ade-core.1";
  let socket: WebSocket | undefined;
  return {
    open: (handlers) =>
      new Promise<void>((resolve, reject) => {
        const connection = new WebSocket(url, subprotocol);
        socket = connection;
        connection.binaryType = "arraybuffer";
        connection.onopen = () => {
          if (connection.protocol !== subprotocol) {
            reject(new Error("Core did not select ade-core.1"));
            connection.close(1002);
          } else {
            resolve();
          }
        };
        connection.onmessage = ({ data }: MessageEvent<unknown>) => {
          if (typeof data === "string") handlers.frame(data);
          else if (data instanceof ArrayBuffer)
            handlers.frame(new Uint8Array(data));
          else handlers.closed(new Error("Invalid WebSocket message"));
        };
        connection.onerror = () =>
          reject(new Error("Core WebSocket open failed"));
        connection.onclose = ({ code }) => {
          const error = new Error(`Core WebSocket closed (${code})`);
          reject(error);
          handlers.closed(error);
        };
      }),
    async send(text) {
      if (!socket || socket.readyState !== WebSocket.OPEN)
        throw new Error("Core WebSocket is closed");
      socket.send(text);
    },
    close: () => socket?.close(),
  };
}

type BridgeMessage = ArrayBuffer | Uint8Array | string;

/** A bridge error outside the protocol (core-ipc.md 2.2), such as `core_unreachable`. */
export class BridgeError extends Error {
  constructor(
    readonly code: string,
    readonly detail: string,
    /** What kept the core from opening, where the bridge can tell. */
    readonly cause?: string,
  ) {
    super(detail ? `${code}: ${detail}` : code);
  }
}

/** The bridge's last message: the core closed the connection or the socket failed. */
export class BridgeEnded extends Error {
  constructor(
    readonly reason: string,
    readonly detail: string | null,
  ) {
    super(
      detail
        ? `Core connection ended (${reason}): ${detail}`
        : `Core connection ended (${reason})`,
    );
  }
}

const END = 0xff;

function bridgeError(error: unknown): Error {
  if (error instanceof Error) return error;
  if (typeof error === "object" && error !== null && "code" in error) {
    const { code, detail, cause } = error as {
      code: unknown;
      detail?: unknown;
      cause?: unknown;
    };
    if (typeof code === "string")
      return new BridgeError(
        code,
        typeof detail === "string" ? detail : "",
        typeof cause === "string" ? cause : undefined,
      );
  }
  return new Error(String(error));
}

function ended(text: string): BridgeEnded {
  const value: unknown = JSON.parse(text);
  if (typeof value !== "object" || value === null || !("reason" in value))
    throw new Error("Invalid core bridge end message");
  const { reason, detail } = value as { reason: unknown; detail?: unknown };
  if (typeof reason !== "string")
    throw new Error("Invalid core bridge end message");
  return new BridgeEnded(reason, typeof detail === "string" ? detail : null);
}

/** The Tauri commands and channel of the desktop bridge. */
export interface TauriBridge<Conn> {
  open(channel: (message: BridgeMessage) => void): Promise<{ conn: Conn }>;
  send(conn: Conn, body: Uint8Array): Promise<void>;
  close(conn: Conn): Promise<void>;
}

/**
 * Channel messages are the type byte and the payload: 0x00 a JSON text
 * frame, 0x01 a binary data frame, 0xFF the end (nothing follows it). Each
 * request body is 0x00 and one JSON frame; the client sends one at a time.
 */
export function bridgeCarrier<Conn>(bridge: TauriBridge<Conn>): Carrier {
  let connection: { conn: Conn } | undefined;
  let closed = false;
  let finished = false;
  const decoder = new TextDecoder("utf-8", { fatal: true });
  return {
    async open(handlers) {
      const finish = (error: Error) => {
        finished = true;
        handlers.closed(error);
      };
      const opened = await bridge.open((message) => {
        if (closed || finished) return;
        try {
          const bytes =
            typeof message === "string"
              ? fromBase64(message)
              : new Uint8Array(message);
          const body = bytes.subarray(1);
          if (bytes[0] === 0) handlers.frame(decoder.decode(body));
          else if (bytes[0] === 1) handlers.frame(body);
          else if (bytes[0] === END) finish(ended(decoder.decode(body)));
          else finish(new Error("Invalid core bridge frame type"));
        } catch {
          finish(new Error("Invalid core bridge message"));
        }
      });
      if (closed) await bridge.close(opened.conn);
      else connection = opened;
    },
    async send(text) {
      if (!connection || closed || finished)
        throw new Error("Core bridge is closed");
      const payload = utf8.encode(text);
      const body = new Uint8Array(payload.length + 1);
      body.set(payload, 1);
      await bridge.send(connection.conn, body);
    },
    close() {
      closed = true;
      if (connection) void bridge.close(connection.conn).catch(() => undefined);
    },
  };
}

/** The desktop bridge's Tauri commands: `core_open`, `core_send`, `core_close`. */
export function tauriBridge(
  onPreviousCore?: (waiting: boolean) => void,
): TauriBridge<number> {
  return {
    async open(deliver) {
      const channel = new Channel<BridgeMessage>(deliver);
      try {
        return await invoke<{ conn: number }>("core_open", {
          channel,
          ...(onPreviousCore && {
            waiting: new Channel<boolean>(onPreviousCore),
          }),
        });
      } catch (error) {
        throw bridgeError(error);
      }
    },
    async send(conn, body) {
      try {
        await invoke("core_send", body, {
          headers: { "ade-conn": String(conn) },
        });
      } catch (error) {
        throw bridgeError(error);
      }
    },
    async close(conn) {
      await invoke("core_close", { conn });
    },
  };
}

/** The bridge's `core_restart` (ADE-10r): stops the core and starts it again. */
export type ShutdownReady = { held_client?: string };

export async function restartDesktopCore(
  update: (status: ShutdownReady | null) => void,
): Promise<void> {
  try {
    const progress = new Channel<ShutdownReady | null>(update);
    await invoke("core_restart", { progress });
  } catch (error) {
    throw bridgeError(error);
  }
}

/**
 * `core_open` starts the core and connects to it, and each of its steps has a
 * limit: at most 10 s each to look for the core's task and to register it,
 * 10 s for the start, 10 s for the endpoint and up to 60 s for a previous
 * core to end (platform.md 3.2, core-ipc.md 2.2). This watchdog outlasts
 * those native bounds so the native cause can reach the window.
 */
const OPEN_BOUND_MS = 105_000;

/** The desktop window's carrier to the core. */
export function desktopCarrier(
  onPreviousCore?: (waiting: boolean) => void,
): Carrier {
  return {
    ...bridgeCarrier(tauriBridge(onPreviousCore)),
    openBoundMs: OPEN_BOUND_MS,
  };
}
