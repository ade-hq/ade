import type { Wire } from "./wire.generated";

export type Operation = keyof Wire["operations"];
export type Args<K extends Operation> = Wire["operations"][K]["args"];
export type Result<K extends Operation> = Wire["operations"][K]["result"];
type IdempotentOperation = {
  [K in Operation]: Wire["operations"][K]["idempotent"] extends true
    ? K
    : never;
}[Operation];
export type KeySubmission = "account.key_add" | "account.key_replace";
export type Mutation = Exclude<IdempotentOperation, KeySubmission>;
export type RequestOperation = Exclude<Operation, IdempotentOperation>;
export type ClientFrame =
  | Wire["hello"]
  | { t: "req"; id: number; op: Operation; args: unknown; op_id?: string }
  | { t: "ntf"; op: "stream.ack"; args: Wire["ack"] };

type Response =
  | { t: "res"; id: number; ev: number; ok: true; result: object }
  | { t: "res"; id: number; ev: number; ok: false; error: Wire["error"] };

export type ServerFrame =
  | Wire["welcome"]
  | Wire["bye"]
  | Response
  | Wire["streamEvent"]
  | Wire["subscriptionEvent"]
  | Wire["lagged"];

export type DataFrame = {
  kind: "output" | "snapshot";
  stream: number;
  seq: number;
  last: boolean;
  bytes: Uint8Array;
};

export const PREFACE_LIMIT = 65_536;
export const CHUNK_LIMIT = 65_536;
const HEADER_BYTES = 16;
export const utf8 = new TextEncoder();

function record(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function integer(
  value: unknown,
  min = 0,
  max = Number.MAX_SAFE_INTEGER,
): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value >= min &&
    value <= max
  );
}

function u32(value: unknown): value is number {
  return integer(value, 0, 0xffff_ffff);
}

function cursor(value: unknown): value is Wire["cursor"] {
  return record(value) && typeof value.epoch === "string" && integer(value.ev);
}

function size(value: Record<string, unknown>): boolean {
  return integer(value.cols, 2, 500) && integer(value.rows, 1, 500);
}

function streamEvent(name: string, data: Record<string, unknown>): boolean {
  switch (name) {
    case "speech.job":
      return (
        typeof data.job_id === "string" &&
        (data.state === "preparing" ||
          data.state === "done" ||
          data.state === "cancelled" ||
          (data.state === "failed" && typeof data.reason === "string") ||
          (data.state === "streaming" && integer(data.bytes, 1, 2_097_152)))
      );
    case "stream.snapshot":
      return (
        integer(data.snap, 1, 0xffff_ffff) &&
        integer(data.seq) &&
        integer(data.generation, 1) &&
        size(data) &&
        data.encoding === "vt-replay-1" &&
        integer(data.bytes, 0, 2_097_152)
      );
    case "stream.resized":
      return integer(data.seq) && size(data);
    case "stream.size_owner":
      return typeof data.owner === "boolean";
    case "stream.generation":
      return integer(data.seq) && integer(data.generation, 1);
    case "stream.resync":
      return data.reason === "lagged";
    case "stream.ended":
      return (
        integer(data.final_seq) &&
        (data.reason === "closed" ||
          data.reason === "core_stopping" ||
          data.reason === "revoked")
      );
    default:
      return false;
  }
}

function envelope(value: unknown): value is ServerFrame {
  if (!record(value)) return false;
  switch (value.t) {
    case "welcome": {
      const { core, limits } = value;
      return (
        value.protocol === 1 &&
        record(core) &&
        typeof core.instance_id === "string" &&
        record(limits) &&
        integer(limits.max_frame_bytes, 1) &&
        integer(limits.max_inflight, 1) &&
        integer(limits.max_input_bytes, 1) &&
        integer(limits.input_queue_bytes, 1) &&
        integer(limits.max_snapshot_bytes, 1) &&
        integer(limits.max_outbound_bytes, 1)
      );
    }
    case "bye":
      return (
        typeof value.code === "string" &&
        typeof value.message === "string" &&
        (value.reconnect_after_ms === null || integer(value.reconnect_after_ms))
      );
    case "res": {
      if (!u32(value.id) || !integer(value.ev)) return false;
      const error = value.error;
      return value.ok === true
        ? record(value.result)
        : value.ok === false &&
            record(error) &&
            typeof error.code === "string" &&
            typeof error.message === "string" &&
            typeof error.retryable === "boolean" &&
            typeof error.admitted === "boolean" &&
            record(error.details);
    }
    case "evt":
      if (typeof value.name !== "string" || !record(value.data)) return false;
      if (u32(value.stream)) return streamEvent(value.name, value.data);
      if (!u32(value.sub)) return false;
      return value.name === "events.lagged"
        ? cursor(value.data.cursor)
        : integer(value.ev);
    default:
      return false;
  }
}

export function decodeServerFrame(text: string, maxBytes: number): ServerFrame {
  if (text.length > maxBytes || utf8.encode(text).byteLength > maxBytes)
    throw new Error("IPC JSON frame exceeds the negotiated limit");
  const value: unknown = JSON.parse(text);
  if (!envelope(value)) throw new Error("Invalid IPC server frame");
  const payload =
    value.t === "res" && value.ok
      ? value.result
      : value.t === "evt"
        ? value.data
        : undefined;
  normalizeTerminalWaits(payload);
  return value;
}

function normalizeTerminalWaits(payload: unknown) {
  if (!record(payload)) return;
  const normalize = (terminal: unknown) => {
    if (
      record(terminal) &&
      record(terminal.waits) &&
      terminal.waits.reason === "start_refused"
    )
      delete terminal.waits;
  };
  normalize(payload.terminal);
  if (Array.isArray(payload.terminals)) payload.terminals.forEach(normalize);
  if (record(payload.snapshot)) normalizeTerminalWaits(payload.snapshot);
  if (record(payload.operation))
    normalizeTerminalWaits(payload.operation.result);
}

export function decodeDataFrame(
  bytes: Uint8Array,
  maxBytes: number,
): DataFrame {
  if (
    bytes.length <= HEADER_BYTES ||
    bytes.length > Math.min(maxBytes, HEADER_BYTES + CHUNK_LIMIT)
  )
    throw new Error("Invalid IPC binary frame size");
  const header = new DataView(bytes.buffer, bytes.byteOffset, HEADER_BYTES);
  const kind = header.getUint8(0);
  const flags = header.getUint8(1);
  const seq = Number(header.getBigUint64(8));
  if (
    (kind !== 1 && kind !== 2) ||
    flags > (kind === 1 ? 0 : 1) ||
    header.getUint16(2) !== 0 ||
    !integer(seq) ||
    (kind === 1 && !integer(seq + bytes.length - HEADER_BYTES))
  )
    throw new Error("Invalid IPC binary frame header");
  return {
    kind: kind === 1 ? "output" : "snapshot",
    stream: header.getUint32(4),
    seq,
    last: flags === 1,
    bytes: bytes.subarray(HEADER_BYTES),
  };
}

export function encodeDataFrame(frame: DataFrame): Uint8Array {
  const buffer = new Uint8Array(HEADER_BYTES + frame.bytes.length);
  const header = new DataView(buffer.buffer);
  header.setUint8(0, frame.kind === "output" ? 1 : 2);
  header.setUint8(1, frame.last ? 1 : 0);
  header.setUint32(4, frame.stream);
  header.setBigUint64(8, BigInt(frame.seq));
  buffer.set(frame.bytes, HEADER_BYTES);
  return buffer;
}

export function base64(bytes: Uint8Array): string {
  // Stay within JS engines' argument count limit even on large paste chunks.
  let text = "";
  for (let index = 0; index < bytes.length; index += 8192)
    text += String.fromCharCode(...bytes.subarray(index, index + 8192));
  return btoa(text);
}

export function fromBase64(text: string): Uint8Array {
  return Uint8Array.from(atob(text), (char) => char.charCodeAt(0));
}
