// One list the core holds, as this window last read it. A change that comes
// while a read is on its way asks for one more read after it, so the last
// answer is never older than the last event. A refused read keeps the rows
// known before and says that it failed.
import { createSignal, type Accessor } from "solid-js";

export interface Read<T> {
  state: "loading" | "ready" | "failed";
  rows: readonly T[];
}

export interface Reader<T> {
  read: Accessor<Read<T>>;
  /** The same at once, for code that runs between a write and its flush. */
  latest(): Read<T>;
  /**
   * Reads again; a list that failed says that it loads until the answer. Ends
   * with that reading, also when it is refused.
   */
  refresh(): Promise<void>;
  /** The subscription before the read was refused, or is asked for again. */
  mark(state: "failed" | "loading"): void;
  close(): void;
}

/** Runs jobs one after another, so many projects never fill the connection. */
export function createQueue() {
  let last: Promise<void> = Promise.resolve();
  return (job: () => Promise<void>): void => {
    last = last.then(job, job);
  };
}

export type Queue = ReturnType<typeof createQueue>;

export function createReader<T>(
  enqueue: Queue,
  load: () => Promise<readonly T[]>,
  /** What an earlier connection read; it stands until the first answer. */
  known: readonly T[] = [],
): Reader<T> {
  let latest: Read<T> = { state: "loading", rows: known };
  const [read, setRead] = createSignal(latest);
  const put = (state: Read<T>["state"], rows = latest.rows) => {
    if (closed) return;
    const next = { state, rows };
    latest = next;
    setRead(next);
  };
  let busy = false;
  let reading = Promise.resolve();
  let again = false;
  let closed = false;
  async function run() {
    do {
      again = false;
      if (closed) break;
      try {
        put("ready", await load());
      } catch {
        put("failed");
      }
    } while (again);
    busy = false;
  }
  return {
    read,
    latest: () => latest,
    refresh() {
      if (latest.state === "failed") put("loading");
      if (busy) again = true;
      else {
        busy = true;
        reading = new Promise((done) => enqueue(() => run().then(done)));
      }
      return reading;
    },
    mark: (state) => put(state),
    close() {
      closed = true;
    },
  };
}
