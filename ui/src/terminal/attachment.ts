import { ClosedHere, deferred, type CoreClient } from "../ipc/client";
import { integer, type DataFrame, type Result } from "../ipc/wire";
import type { Wire } from "../ipc/wire.generated";
import { InputWriter, type InputTarget } from "./input";

type Attach = Result<"terminal.attach">;
type StreamEvent = Wire["streamEvent"];
type Snapshot = Extract<StreamEvent, { name: "stream.snapshot" }>["data"];
type Packet = StreamEvent | DataFrame;
type Mode = Attach["mode"];
type Status = "detached" | "attaching" | "attached" | "ended" | "error";
type Resume = { epoch: string; seq: number };

export interface TerminalDisplay {
  reset(isCurrent: () => boolean): void | Promise<void>;
  resize(cols: number, rows: number): void;
  resized?(cols: number, rows: number, elapsedMs?: number): void;
  generationChanged?(): void;
  /** `live`: the program wrote it now, unlike a snapshot or a replay. */
  write(bytes: Uint8Array, done: () => void, live: boolean): void;
}

type Segment = {
  creditUsed: number;
  snap: number;
  seq?: number;
  snapshot?: { meta: Snapshot; buffer: Uint8Array; offset: number };
};

type Attachment = {
  client: CoreClient;
  server: Attach;
  generation: number;
  segment: Segment;
  /** This attachment decides the PTY's size (core-ipc 4.5.6). */
  owner: boolean;
  started?: true;
  ended?: true;
  resizeRequest?: { size: Wire["size"]; at: number };
};

const WINDOW_BYTES = 65_536;

/** How long a destroyed view's stream waits for its accepted input (ADE-73). */
const DRAIN_MS = 10_000;

/** Draws nothing: the display of a view that is gone. */
const nowhere: TerminalDisplay = {
  reset() {},
  resize() {},
  write(_bytes, done) {
    done();
  },
};

export class TerminalAttachment {
  private active?: Attachment;
  private resume?: Resume;
  private tail = Promise.resolve();
  private unlisten: (() => void)[] = [];
  private revision = 0;
  private opening?: AbortController;
  private recovered = false;
  private readonly writer = new InputWriter();
  private readonly cancelPendingInsert = deferred<undefined>();
  private pendingInput?: ReturnType<
    typeof deferred<InputTarget | undefined>
  > & {
    client: CoreClient;
  };

  constructor(
    readonly terminalId: string,
    private display: TerminalDisplay,
    private readonly status: (state: Status, error?: unknown) => void,
    private readonly mode?: Mode,
    private readonly sizeOwner?: (owner: boolean) => void,
    private readonly history?: (lines: number) => void,
  ) {}

  /** Whether the PTY takes this view's size. A core without size owners always does. */
  get ownsSize(): boolean {
    return this.active?.owner ?? true;
  }

  get canResize(): boolean {
    return this.writable() !== undefined;
  }

  get generation(): number | undefined {
    return this.active?.generation;
  }

  get hasOutputBytes(): boolean {
    return (this.active?.segment.seq ?? 0) > 0;
  }

  async attach(client: CoreClient, after?: Promise<void>): Promise<void> {
    if (this.active || this.unlisten.length) await this.detach();
    this.recovered = false;
    await this.open(client, after);
  }

  private async open(client: CoreClient, after?: Promise<void>) {
    this.opening?.abort();
    const opening = new AbortController();
    this.opening = opening;
    const revision = ++this.revision;
    const resume = this.resume;
    this.attaching(client);
    try {
      if (after) await after;
      if (this.revision !== revision) return;
      await client.request(
        "terminal.attach",
        {
          terminal_id: this.terminalId,
          window_bytes: WINDOW_BYTES,
          ...(this.mode ? { mode: this.mode } : {}),
          ...(resume ? { resume } : {}),
        },
        (server) => {
          const validStream = integer(server.stream, 0, 0xffff_ffff);
          if (this.revision !== revision) {
            if (validStream) void this.release(client, server.stream);
            return;
          }
          const replay = server.mode_used === "replay";
          if (
            !validStream ||
            !integer(server.seq_head) ||
            !integer(server.generation, 1) ||
            typeof server.output_epoch !== "string" ||
            (!replay && server.mode_used !== "snapshot") ||
            (replay &&
              (!resume ||
                resume.epoch !== server.output_epoch ||
                resume.seq > server.seq_head))
          ) {
            if (validStream) void this.release(client, server.stream);
            throw new Error("Invalid terminal attachment result");
          }

          const segment: Segment = {
            snap: 0,
            creditUsed: 0,
            seq: replay ? resume?.seq : undefined,
          };
          const active: Attachment = {
            client,
            server,
            segment,
            generation: server.generation,
            owner: server.size_owner ?? true,
          };
          this.active = active;
          this.sizeOwner?.(active.owner);
          // The view keeps the core's terminal history before any frame of
          // this attachment arrives (core-ipc 4.5.4, ADE-39).
          if (integer(server.history_lines, 0, 0xffff_ffff))
            this.history?.(server.history_lines);
          if (!replay) this.resume = undefined;
          this.unlisten = [
            client.onEvent((event) => {
              if ("stream" in event && event.stream === server.stream) {
                this.receive(active, event);
              } else if (event.name === "terminal.updated") {
                const { id, generation, state } = event.data.terminal;
                if (
                  server.state === "starting" &&
                  !active.started &&
                  id === this.terminalId &&
                  generation === server.generation &&
                  state === "running"
                ) {
                  // Reject keys queued during startup as before.
                  this.settleInput();
                  active.started = true;
                  // The view fits again once its resize can reach the PTY.
                  if (this.writable()) this.attached();
                }
              }
            }),
            client.onData((frame) => {
              if (frame.stream === server.stream) this.receive(active, frame);
            }),
            client.onClose((error) => {
              if (this.active !== active) return;
              this.clear();
              // ADE-658: closed by this side, the view waits for the next one.
              this.status(
                error instanceof ClosedHere ? "detached" : "error",
                error,
              );
            }),
          ];
          if (replay && resume?.seq === server.seq_head) this.attached();
        },
        {
          read: true,
          signal: opening.signal,
          slow: (error) => {
            if (this.revision === revision) this.status("error", error);
          },
          late: ({ stream }) => {
            if (integer(stream, 0, 0xffff_ffff))
              void this.release(client, stream);
          },
        },
      );
    } catch (error) {
      if (this.revision === revision && !opening.signal.aborted) {
        this.settleInput();
        this.status("error", error);
      }
    } finally {
      if (this.opening === opening) this.opening = undefined;
    }
  }

  private receive(active: Attachment, packet: Packet) {
    if (this.active !== active) return;
    if ("name" in packet && packet.name === "stream.ended") {
      // Disconnect can clear the attachment before queued writes finish.
      active.ended = true;
      this.resume = undefined;
    }
    if ("name" in packet && packet.name === "stream.size_owner") {
      // Not positional: it holds for whatever the view shows next.
      active.owner = packet.data.owner;
      this.sizeOwner?.(active.owner);
      return;
    }
    if ("name" in packet && packet.name === "stream.resync") {
      active.segment = { snap: active.segment.snap, creditUsed: 0 };
      this.resume = undefined;
      this.attaching(active.client);
      return;
    }

    const segment = active.segment;
    if ("kind" in packet && packet.kind === "output") {
      segment.creditUsed += packet.bytes.length;
      if (segment.creditUsed > WINDOW_BYTES) {
        this.recover(
          active,
          new Error("Terminal output exceeded stream credit"),
        );
        return;
      }
    }
    this.tail = this.tail
      .then(async () => {
        if (!this.isCurrent(active, segment)) return;
        await this.apply(active, segment, packet);
      })
      .catch((error: unknown) => {
        if (this.isCurrent(active, segment)) this.recover(active, error);
      });
  }

  private async apply(active: Attachment, segment: Segment, packet: Packet) {
    if ("name" in packet) {
      switch (packet.name) {
        case "stream.snapshot": {
          const meta = packet.data;
          if (
            segment.seq !== undefined ||
            segment.snapshot ||
            meta.snap <= segment.snap ||
            meta.bytes > active.client.welcome.limits.max_snapshot_bytes
          )
            throw new Error("Unexpected terminal snapshot");
          segment.snapshot = {
            meta,
            buffer: new Uint8Array(meta.bytes),
            offset: 0,
          };
          if (!meta.bytes) await this.applySnapshot(active, segment);
          return;
        }
        case "stream.resized": {
          this.expectPosition(segment, packet.data.seq);
          const { cols, rows } = packet.data;
          const request = active.resizeRequest;
          const elapsedMs =
            request?.size.cols === cols && request.size.rows === rows
              ? performance.now() - request.at
              : undefined;
          if (elapsedMs !== undefined) active.resizeRequest = undefined;
          if (this.display.resized) this.display.resized(cols, rows, elapsedMs);
          else this.display.resize(cols, rows);
          return;
        }
        case "stream.generation":
          this.expectPosition(segment, packet.data.seq);
          active.generation = packet.data.generation;
          active.resizeRequest = undefined;
          this.display.generationChanged?.();
          return;
        case "stream.ended":
          this.clear();
          this.status("ended");
          return;
        case "stream.resync":
        case "stream.size_owner":
        case "speech.job":
          return;
      }
    }

    if (packet.kind === "snapshot") {
      const snapshot = segment.snapshot;
      if (
        !snapshot ||
        packet.seq !== snapshot.meta.seq ||
        snapshot.offset + packet.bytes.length > snapshot.buffer.length
      )
        throw new Error("Unexpected terminal snapshot chunk");
      snapshot.buffer.set(packet.bytes, snapshot.offset);
      snapshot.offset += packet.bytes.length;
      if (packet.last !== (snapshot.offset === snapshot.buffer.length))
        throw new Error("Invalid terminal snapshot boundary");
      if (packet.last) await this.applySnapshot(active, segment);
      return;
    }

    this.expectPosition(segment, packet.seq);
    // A replay ends at `seq_head`; what follows is live.
    const replayed = Math.min(
      Math.max(active.server.seq_head - packet.seq, 0),
      packet.bytes.length,
    );
    if (replayed) {
      await this.write(packet.bytes.subarray(0, replayed), false);
      if (!this.isCurrent(active, segment)) return;
    }
    if (replayed < packet.bytes.length)
      await this.write(packet.bytes.subarray(replayed), true);
    if (!this.isCurrent(active, segment)) return;
    segment.creditUsed -= packet.bytes.length;
    await this.applied(active, segment, packet.seq + packet.bytes.length);
  }

  private async applySnapshot(active: Attachment, segment: Segment) {
    const snapshot = segment.snapshot;
    if (!snapshot) throw new Error("Missing terminal snapshot");
    const { meta, buffer } = snapshot;
    const resetting = this.display.reset(() => this.isCurrent(active, segment));
    if (resetting) {
      await resetting;
      if (!this.isCurrent(active, segment)) return;
    }
    this.display.resize(meta.cols, meta.rows);
    if (buffer.length) await this.write(buffer, false);
    if (!this.isCurrent(active, segment)) return;
    segment.snapshot = undefined;
    segment.snap = meta.snap;
    active.generation = meta.generation;
    await this.applied(active, segment, meta.seq);
  }

  private async applied(active: Attachment, segment: Segment, seq: number) {
    segment.seq = seq;
    if (!active.ended) this.resume = { epoch: active.server.output_epoch, seq };
    await active.client.ack({
      stream: active.server.stream,
      seq,
      snap: segment.snap,
    });
    if (this.isCurrent(active, segment) && seq >= active.server.seq_head) {
      this.recovered = false;
      this.attached();
    }
  }

  private expectPosition(segment: Segment, seq: number) {
    if (segment.seq !== seq) throw new Error("Gap in terminal output");
  }

  private write(bytes: Uint8Array, live: boolean): Promise<void> {
    // A detach during a write must request a new snapshot. The completion can
    // no longer prove where the retained display ends.
    this.resume = undefined;
    return new Promise((done) => this.display.write(bytes, done, live));
  }

  private isCurrent(active: Attachment, segment: Segment): boolean {
    return this.active === active && active.segment === segment;
  }

  private recover(active: Attachment, error: unknown) {
    if (this.active !== active) return;
    this.resume = undefined;
    this.clear();
    const released = this.release(active.client, active.server.stream);
    if (this.recovered) {
      this.status("error", error);
      return;
    }
    this.recovered = true;
    void this.open(active.client, released);
  }

  private attaching(client: CoreClient) {
    if (!this.pendingInput && this.mode !== "view") {
      this.pendingInput = {
        client,
        ...deferred<InputTarget | undefined>(),
      };
    }
    this.status("attaching");
  }

  private attached() {
    const active = this.writable();
    if (active)
      this.settleInput({
        stream: active.server.stream,
        generation: active.generation,
      });
    else this.settleInput();
    this.status("attached");
  }

  private settleInput(target?: InputTarget) {
    this.pendingInput?.resolve(target);
    this.pendingInput = undefined;
  }

  private clear() {
    this.revision++;
    this.opening?.abort();
    this.active = undefined;
    this.settleInput();
    for (const cleanup of this.unlisten) cleanup();
    this.unlisten = [];
  }

  private async release(client: CoreClient, stream: number) {
    await client.request("terminal.detach", { stream }).catch(() => undefined);
  }

  async detach() {
    const active = this.active;
    this.clear();
    this.status("detached");
    if (active) await this.release(active.client, active.server.stream);
  }

  /**
   * The view is destroyed. Input it already accepted still reaches the
   * terminal, then the stream is released (ADE-73 review B1): leaving
   * «Терминалы» right after Enter must not drop the line. Nothing is drawn
   * meanwhile, and a later view starts from a fresh display buffer.
   */
  dispose() {
    this.resume = undefined;
    this.display = nowhere;
    this.cancelPendingInsert.resolve(undefined);
    this.cancelUnattached();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const bound = new Promise<void>((done) => {
      timer = setTimeout(done, DRAIN_MS);
    });
    void Promise.race([this.writer.drained(), bound]).then(() => {
      clearTimeout(timer);
      return this.detach();
    });
  }

  /** Complete input already accepted for this view before reusing its display. */
  async finish() {
    this.cancelPendingInsert.resolve(undefined);
    this.cancelUnattached();
    await this.writer.drained();
    await this.detach();
    await this.tail;
  }

  private cancelUnattached() {
    if (this.active) return;
    this.opening?.abort();
    this.settleInput();
  }

  input(bytes: Uint8Array): Promise<void> {
    const pending = this.pendingInput;
    const active = this.writable();
    const revision = this.revision;
    const isCurrent = ({ stream, generation }: InputTarget) => {
      const current = this.writable();
      return (
        this.revision === revision &&
        current?.server.stream === stream &&
        current.generation === generation
      );
    };
    if (pending)
      return this.writer.write(
        pending.client,
        pending.promise,
        bytes,
        isCurrent,
      );
    if (!active) return Promise.resolve();
    return this.writer.write(
      active.client,
      {
        stream: active.server.stream,
        generation: active.generation,
      },
      bytes,
      isCurrent,
    );
  }

  insertFile(
    uploadId: string,
    index: number,
    generation: number,
    pathOnly: boolean,
    automatic: boolean,
    current: () => boolean,
    writing: () => void,
  ): Promise<boolean> {
    const pending = this.pendingInput;
    const target = this.writable();
    const revision = this.revision;
    return this.writer.afterInput(async () => {
      // A retiring view must release an unsent insert without canceling
      // accepted keys that still need the same snapshot.
      const ready =
        pending &&
        (await Promise.race([
          this.cancelPendingInsert.promise,
          pending.promise,
        ]));
      const active = this.writable();
      if (
        !current() ||
        !active ||
        this.revision !== revision ||
        active.generation !== generation ||
        (pending
          ? ready?.stream !== active.server.stream ||
            ready.generation !== generation
          : target !== active)
      )
        return false;
      writing();
      const result = await active.client.request("attachment.put", {
        action: "insert",
        upload_id: uploadId,
        index,
        stream: active.server.stream,
        expect_generation: generation,
        ...(pathOnly ? { path_only: true } : {}),
        ...(automatic ? {} : { explicit: true }),
      });
      if (!("written" in result) || !integer(result.written, 1))
        throw new Error("The core did not confirm attachment insertion");
      return true;
    });
  }

  /** Tell the core the size this view wants. `claim` also makes it the size owner. */
  async resize(size: Wire["size"], claim = false): Promise<void> {
    const active = this.writable();
    if (!active) return;
    const { generation } = active;
    const { stream } = active.server;
    const request = { size, at: performance.now() };
    active.resizeRequest = request;
    await active.client
      .request("terminal.resize", {
        stream,
        expect_generation: generation,
        ...size,
        ...(claim ? { claim: true } : {}),
      })
      .catch((error: unknown) => {
        if (active.resizeRequest === request) active.resizeRequest = undefined;
        throw error;
      });
  }

  private writable() {
    const active = this.active;
    const seq = active?.segment.seq;
    return active &&
      !active.ended &&
      seq !== undefined &&
      seq >= active.server.seq_head &&
      active.server.mode === "control" &&
      (active.server.state === "starting"
        ? active.started && active.generation === active.server.generation
        : active.server.state === "running" ||
          active.generation > active.server.generation)
      ? active
      : undefined;
  }
}
