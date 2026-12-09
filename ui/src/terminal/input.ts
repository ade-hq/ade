import { base64 } from "../ipc/wire";
import type { CoreClient } from "../ipc/client";

export type InputTarget = { stream: number; generation: number };
export type InputConnection = Pick<CoreClient, "request" | "welcome">;

/** Serialize keyboard and paste for this terminal. The core serializes across views. */
export class InputWriter {
  private tail = Promise.resolve();
  private queued = 0;

  drained(): Promise<void> {
    return this.tail;
  }

  write(
    client: InputConnection,
    destination: InputTarget | Promise<InputTarget | undefined>,
    bytes: Uint8Array,
    isCurrent: (target: InputTarget) => boolean,
  ): Promise<void> {
    const { max_input_bytes, input_queue_bytes, max_frame_bytes } =
      client.welcome.limits;
    if (!bytes.length) return Promise.resolve();

    if (this.queued + bytes.length > input_queue_bytes)
      return Promise.reject(new Error("Terminal input queue is full"));

    this.queued += bytes.length;
    const item = this.tail
      .then(async () => {
        const target = await destination;
        if (!target) throw new Error("Terminal did not attach for input");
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
        const chunkSize = Math.min(
          65_536,
          max_input_bytes,
          Math.floor((max_frame_bytes - overhead) / 4) * 3,
        );
        if (chunkSize < 1) throw new Error("Terminal input frame is too small");
        for (let start = 0; start < bytes.length; start += chunkSize) {
          if (!isCurrent(target))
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
      })
      .finally(() => {
        this.queued -= bytes.length;
      });
    // A rejected or ambiguous write never retries or poisons the next item.
    this.tail = item.catch(() => undefined);
    return item;
  }
}
