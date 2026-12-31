import { base64 } from "../ipc/wire";
import { deferred, type CoreClient } from "../ipc/client";

export type InputTarget = { stream: number; generation: number };
export type InputConnection = Pick<CoreClient, "request" | "welcome">;

type Destination = InputTarget | Promise<InputTarget | undefined>;

type Write = {
  client: InputConnection;
  destination: Destination;
  bytes: Uint8Array;
  isCurrent: (target: InputTarget) => boolean;
  /** Only text may share a request. */
  text: boolean;
  batch: number;
  done: ReturnType<typeof deferred<void>>;
};

/** No target's numbers take more room in a request. */
const widestTarget: InputTarget = {
  stream: 0xffff_ffff,
  generation: Number.MAX_SAFE_INTEGER,
};

const decoder = new TextDecoder();

/**
 * Whether a write is text alone. Enter, Backspace, every other key that is no
 * character, and a bracketed paste all hold a control code. Typed characters,
 * an input method's words, a suggestion and dictation hold none.
 */
function isText(bytes: Uint8Array): boolean {
  return !/\p{Cc}/u.test(decoder.decode(bytes));
}

function sameDestination(one: Destination, other: Destination): boolean {
  if (one instanceof Promise || other instanceof Promise) return one === other;
  return one.stream === other.stream && one.generation === other.generation;
}

/** How many bytes one request can carry to this target. */
function requestBytes(client: InputConnection, target: InputTarget): number {
  const { max_input_bytes, max_frame_bytes } = client.welcome.limits;
  // Serialize a one-group envelope to find the space available to base64.
  const overhead = JSON.stringify({
    t: "req",
    id: 0xffff_ffff,
    op: "terminal.input",
    args: {
      stream: target.stream,
      expect_generation: target.generation,
      data: "",
    },
  }).length;
  return Math.min(
    65_536,
    max_input_bytes,
    Math.floor((max_frame_bytes - overhead) / 4) * 3,
  );
}

function bytesOf(writes: Write[]): Uint8Array {
  const all = new Uint8Array(
    writes.reduce((sum, { bytes }) => sum + bytes.length, 0),
  );
  let offset = 0;
  for (const { bytes } of writes) {
    all.set(bytes, offset);
    offset += bytes.length;
  }
  return all;
}

/** Serialize keyboard and paste for this terminal. The core serializes across views. */
export class InputWriter {
  private tail = Promise.resolve();
  /** Accepted, and in no request yet. */
  private readonly waiting: Write[] = [];
  private queued = 0;
  private batch = 0;

  drained(): Promise<void> {
    return this.tail;
  }

  afterInput<T>(action: () => Promise<T>): Promise<T> {
    this.batch++;
    const result = this.tail.then(action);
    this.tail = result.then(
      () => undefined,
      () => undefined,
    );
    return result;
  }

  write(
    client: InputConnection,
    destination: Destination,
    bytes: Uint8Array,
    isCurrent: (target: InputTarget) => boolean,
  ): Promise<void> {
    if (!bytes.length) return Promise.resolve();

    if (this.queued + bytes.length > client.welcome.limits.input_queue_bytes)
      return Promise.reject(new Error("Terminal input queue is full"));

    this.queued += bytes.length;
    const done = deferred<void>();
    this.waiting.push({
      client,
      destination,
      bytes,
      isCurrent,
      text: isText(bytes),
      batch: this.batch,
      done,
    });
    // One turn for each write, so the tail ends after all of them. A write that
    // went with the text before it leaves its turn to whatever waits then.
    this.tail = this.tail.then(() => this.sendNext());
    return done.promise;
  }

  /**
   * The next write. Text takes the text right behind it along, as far as one
   * request holds it, so a slow answer costs a sentence one round trip and not
   * one for each character (ADE-700). An Enter in one piece with text could
   * pass for a part of a paste, and the line would stay unsent.
   */
  private take(): Write[] {
    const [first] = this.waiting;
    if (!first) return [];
    const room = requestBytes(first.client, widestTarget);
    let size = 0;
    const end = this.waiting.findIndex((next, index) => {
      size += next.bytes.length;
      return (
        index > 0 &&
        !(
          first.batch === next.batch &&
          first.text &&
          next.text &&
          size <= room &&
          next.client === first.client &&
          sameDestination(next.destination, first.destination)
        )
      );
    });
    return this.waiting.splice(0, end < 0 ? this.waiting.length : end);
  }

  private async sendNext(): Promise<void> {
    // From here on nothing joins these writes.
    let writes = this.take();
    const [first] = writes;
    if (!first) return;
    const { client, destination } = first;
    try {
      const target = await destination;
      if (!target) throw new Error("Terminal did not attach for input");
      const chunkSize = requestBytes(client, target);
      if (chunkSize < 1) throw new Error("Terminal input frame is too small");
      // Each write answers for its own target, as it would alone.
      const changed = writes.filter(({ isCurrent }) => !isCurrent(target));
      writes = writes.filter(({ isCurrent }) => isCurrent(target));
      this.fail(changed, new Error("Terminal input target changed"));
      const bytes = bytesOf(writes);
      for (let start = 0; start < bytes.length; start += chunkSize) {
        // Only a write that went alone needs a second request.
        if (start && !first.isCurrent(target))
          throw new Error("Terminal input target changed");
        const chunk = bytes.subarray(start, start + chunkSize);
        const result = await client.request("terminal.input", {
          stream: target.stream,
          expect_generation: target.generation,
          data: base64(chunk),
        });
        if (result.written !== chunk.length)
          throw new Error("Incomplete terminal input");
      }
      this.release(writes);
      for (const { done } of writes) done.resolve();
    } catch (error) {
      // A rejected or ambiguous request never retries or poisons the next one,
      // and every write in it learns of the failure.
      this.fail(writes, error);
    }
  }

  private fail(writes: Write[], error: unknown) {
    this.release(writes);
    for (const { done } of writes) done.reject(error);
  }

  private release(writes: Write[]) {
    for (const { bytes } of writes) this.queued -= bytes.length;
  }
}
