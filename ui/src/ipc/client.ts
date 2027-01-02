import type { Carrier, HandoffCarrier, Incoming } from "./carriers";
import {
  decodeDataFrame,
  decodeServerFrame,
  PREFACE_LIMIT,
  utf8,
  type Args,
  type ClientFrame,
  type DataFrame,
  type KeySubmission,
  type Mutation,
  type Operation,
  type RequestOperation,
  type Result,
  type ServerFrame,
} from "./wire";
import type { Wire } from "./wire.generated";

export class CoreError extends Error {
  constructor(readonly payload: Wire["error"]) {
    super(payload.message);
  }
  get code() {
    return this.payload.code;
  }
}

export class CoreBye extends Error {
  constructor(readonly frame: Wire["bye"]) {
    super(frame.message);
  }
}

/** The core did not answer in time, and nothing said why. */
export class CoreSilent extends Error {}

/** Background work reached the number of places it may occupy. */
class BackgroundFull extends Error {}

export interface RequestOptions<T> {
  /** Unmarked requests are foreground. Event handlers must mark reads. */
  background?: boolean;
  /** A foreground read can wait for a pre-admission overload to clear. */
  read?: boolean;
  /** A foreground view may show a warning while the admitted read continues. */
  slow?: (error: CoreSilent) => void;
  /** Cancels a waiting request or stops delivering its answer to the view. */
  signal?: AbortSignal;
  /** Releases a resource a read abandoned by the view still acquired. */
  late?: (result: T) => void;
}

const ROOM_WAIT_MS = 30_000;
const SLOW_REPLY_MS = 30_000;
const FOREGROUND_PLACES = 8;
const PRESSURE_START = 48;
const PRESSURE_INTERVAL_MS = 60_000;
const ROOM_BACKOFF_MS = [100, 250, 500, 1_000, 2_000, 4_000, 8_000];

function roomUnadmitted(error: unknown, limit: () => number) {
  return (
    error instanceof BackgroundFull ||
    (error instanceof CoreError &&
      error.code === "too_many_requests" &&
      error.payload.retryable &&
      error.payload.admitted === false &&
      error.payload.details.limit === limit())
  );
}

function cancelled() {
  return new ClosedHere("The view no longer needs the request");
}

function waitBeforeRetry(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(cancelled());
      return;
    }
    const timer = setTimeout(() => finish(), ms);
    const abort = () => finish(cancelled());
    function finish(error?: Error) {
      clearTimeout(timer);
      signal?.removeEventListener("abort", abort);
      if (error) reject(error);
      else resolve();
    }
    signal?.addEventListener("abort", abort, { once: true });
  });
}

async function readWhenReady<T>(
  ask: () => Promise<T>,
  limit: () => number,
  due: number,
  signal?: AbortSignal,
): Promise<T> {
  for (let attempt = 0; ; attempt++) {
    try {
      return await ask();
    } catch (error) {
      if (!roomUnadmitted(error, limit)) throw error;
      const left = due - performance.now();
      if (left <= 0)
        throw new CoreSilent("No answer while waiting for request room");
      const delay = ROOM_BACKOFF_MS[attempt] ?? 8_000;
      await waitBeforeRetry(Math.min(left, delay), signal);
    }
  }
}

/** This side closed the connection itself, so its end is no failure. */
export class ClosedHere extends Error {
  constructor(
    message: string,
    /** The request had gone out: whether the core got it is not known. */
    readonly cut = false,
  ) {
    super(message);
  }
}

/**
 * The connection ended before the core answered this request. Why it ended is
 * told to the connection's own listeners (`onClose`).
 */
export class RequestLost extends Error {
  constructor(
    message: string,
    /** As in `ClosedHere`. */
    readonly cut: boolean,
  ) {
    super(message);
  }
}

/** What may go out before the `welcome`: reads, and nothing a press asks for. */
const EARLY: ReadonlySet<Operation> = new Set<Operation>([
  "core.status",
  "events.subscribe",
  "account.plan.get",
  "account.plan.preview",
  "account.resolve",
]);

/**
 * What a press of the pages does without an `op_id`. While nobody knows whether
 * the connection lives (`hold`), these and every operation with an `op_id` are
 * refused; reads go on, since one that is refused would not be asked again if
 * the connection turns out to live. An operation missing here goes out, and if
 * the connection has ended its outcome is not known. `dialogue.turn` also asks
 * for its state, every second.
 */
const ACTS: ReadonlySet<Operation> = new Set<RequestOperation>([
  "account.import.cancel",
  "account.import.confirm",
  "account.limit_policy.set",
  "account.key_cleanup",
  "account.own_skills.set",
  "account.plan.set",
  "account.profile.cancel",
  "account.project.set",
  "account.projection.apply",
  "account.projection.resolve",
  "account.set_default",
  "account.update",
  "agent.answer",
  "agent.codex_task_start_action",
  "agent.go_on",
  "control.approval.decide",
  "control.overage.set",
  "control.session.end",
  "control.session.open",
  "core.cancel_window_close",
  "core.dismiss_restore_summary",
  "core.reload_environment",
  "core.set_autostart",
  "core.set_close_behavior",
  "core.set_folder_trust",
  "core.set_projects_root",
  "device.pair",
  "device.revoke",
  "dialogue.configure_codex",
  "dialogue.turn",
  "lan.configure",
  "lan.pairing_code",
  "local_models.action",
  "meeting.cancel",
  "meeting.delete",
  "meeting.edit",
  "meeting.import",
  "notifications.configure",
  "notifications.connect_telegram",
  "notifications.disconnect_telegram",
  "owner_pages.import_cancel",
  "project.branch.prepare",
  "project.creation_dismiss",
  "project.set_agent_mode",
  "remote.pair",
  "remote.pairing_offer",
  "role.apply_permission_default",
  "role.recovery.set",
  "role.set_control",
  "role.set_profile",
  "role.set_sandbox",
  "settings.set",
  "task.policy.set",
  "terminal.input",
  "worktree.pin",
]);

/** A return to a core that is known: its first reads go out behind the hello. */
export interface EarlyReads {
  /** The welcome before this one; it stands until the new one is here. */
  after: Wire["welcome"];
  /** The hello is on its way. */
  ask: (client: CoreClient) => void;
  /** Called with the welcome, before any answer behind it is read. */
  welcomed: (welcome: Wire["welcome"]) => void;
}

/** How long the core may take from an open connection to its `welcome`. */
export const WELCOME_BOUND_MS = 15_000;

export type EventFrame =
  Wire["streamEvent"] | Wire["subscriptionEvent"] | Wire["lagged"];
type Response = Extract<ServerFrame, { t: "res" }>;
type Pending = {
  op: Operation;
  started: number;
  settle: (response: Response, pending: number) => void;
  reject: (error: Error) => void;
  /** Handed to the carrier, so the core may have it. */
  sent: boolean;
};
type Waiting = {
  start: () => void;
  reject: (error: Error) => void;
};
export type Occupant = {
  operation: Operation;
  count: number;
  oldestMs: number;
};
type Listener<T> = (frame: T) => void;

export type RequestProblem = {
  operation: Operation;
  pending: number;
} & (
  | { kind: "core_error"; error: CoreError }
  | { kind: "request_pressure"; occupants: Occupant[] }
  | {
      kind:
        | "before_welcome"
        | "request_limit"
        | "request_id_in_use"
        | "request_frame"
        | "reply_handler"
        | "core_bye";
    }
);

function listen<T>(
  listeners: Set<Listener<T>>,
  listener: Listener<T>,
): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((accept, refuse) => {
    resolve = accept;
    reject = refuse;
  });
  return { promise, resolve, reject };
}

/** A new UUIDv7, the form of every `op_id` (core-ipc 2.8). */
export function newOpId(): string {
  const bytes = new Uint8Array(16);
  // getRandomValues is available on the LAN HTTP stand as well as secure origins.
  crypto.getRandomValues(bytes);
  const time = Date.now();
  const view = new DataView(bytes.buffer);
  view.setUint16(0, Math.floor(time / 0x1_0000_0000));
  view.setUint32(2, time >>> 0);
  view.setUint8(6, (view.getUint8(6) & 0x0f) | 0x70);
  view.setUint8(8, (view.getUint8(8) & 0x3f) | 0x80);
  const hex = Array.from(bytes, (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
  return [
    hex.slice(0, 8),
    hex.slice(8, 12),
    hex.slice(12, 16),
    hex.slice(16, 20),
    hex.slice(20),
  ].join("-");
}

/** Retain this operation across connections until its outcome is settled. */
export function prepareOperation<K extends Mutation>(
  op: K,
  args: Args<K>,
  /** An id the caller kept, so a resend after a reload is the same operation. */
  opId: string = newOpId(),
) {
  const saved = JSON.stringify(args);
  return {
    opId,
    attempt: (client: CoreClient, signal?: AbortSignal) =>
      client.sendOperation<K>(op, saved, opId, signal),
    receipt: (client: CoreClient) =>
      client.request("operation.get", { op_id: opId }),
  };
}

export class CoreClient {
  private handshake?: {
    resolve: (frame: Wire["welcome"]) => void;
    reject: (error: Error) => void;
  };
  private negotiated?: Wire["welcome"];
  private early?: EarlyReads;
  private failure?: Error;
  private held = false;
  private sends = Promise.resolve();
  private nextId = 0;
  private readonly pending = new Map<number, Pending>();
  private readonly waiting = new Set<Waiting>();
  private lastPressure = -Infinity;
  private readonly events = new Set<Listener<EventFrame>>();
  private readonly data = new Set<Listener<DataFrame>>();
  private readonly responses = new Set<Listener<number>>();
  private readonly closures = new Set<Listener<Error>>();
  private readonly handlers = {
    frame: (message: Incoming) => this.receive(message),
    closed: (error: Error) => this.fail(error),
  };
  private constructor(
    private readonly carrier: Carrier,
    private readonly report?: Listener<RequestProblem>,
  ) {}

  /** Take over an open carrier after a welcome and before any requests. */
  static adopt(carrier: HandoffCarrier, welcome: Wire["welcome"]): CoreClient {
    const client = new CoreClient(carrier);
    client.negotiated = welcome;
    carrier.handoff(client.handlers);
    return client;
  }

  static async connect(
    carrier: Carrier,
    auth?: Wire["hello"]["auth"],
    early?: EarlyReads,
    report?: Listener<RequestProblem>,
  ): Promise<CoreClient> {
    const client = new CoreClient(carrier, report);
    client.early = early;
    const signal = deferred<Wire["welcome"]>();
    client.handshake = signal;
    const hello: Wire["hello"] = {
      t: "hello",
      protocol: { versions: [1] },
      client: { name: "ade-ui", version: "0.1.0" },
      // The core enables the features both sides name (core-ipc 2.7).
      features: [
        "agents",
        "speech",
        "codex_task_starts",
        "accounts",
        "confirm_full_limit",
        "confirm_unknown_limit",
        "account_model_catalog",
        "account_model_catalog_passive",
        "account_profile_recovery",
        "account_profile_status",
        "account_plan",
        "account_limit_policy",
        // ADE-1143: this page knows the stop kind `start_bound`.
        "start_bound",
        // accounts.md 3.4: this page can show and save «all connected subscriptions».
        "account_plan_all",
        "claude_copy_approval",
        "sandbox",
        "size-owner",
        "create_project",
        "usage",
        "window_close",
        // control.md 3.3: the core offers it only where role control holds.
        "control",
        // tasks.md 7.1: the task journal, role mail and receipts.
        "tasks",
        "task_diff",
        "worktree_changes",
        "worktree_commits",
        "project_branches",
        "project_memory_discovery",
        "terminal_files",
        "attachments",
        "project_run",
        "owner_pages",
        "worktree_cleanup",
        "not_done",
        // strictness.md 8: the steps, and `usual` for a project added here.
        "strictness",
        // waiting.md 6: a phone answers an agent's question by its id.
        "agent_answer",
        // accounts.md 1.7: the payer changed while the agent worked.
        "letters_held",
        // waiting.md 2: an idle agent with a letter that nothing wakes it for.
        "unread_wait",
        "unread_wait_routing",
        "read_waiting_mail",
        // waiting.md 2: the one try after a reset failed and nobody else heard.
        "try_failed_wait",
        // waiting.md 2: another payer came during the agent's work.
        "payer_changed_wait",
        "key_sign_in_wait",
        "limit_goes_on",
        "refused_starts",
        // core-ipc.md 4.10: a returning agent whose account gave no answer.
        "restore_limit_unknown",
        "restore_next_check_at",
      ],
      ...(auth ? { auth } : {}),
    };
    const bound = (message: string, ms: number) =>
      setTimeout(() => client.fail(new CoreSilent(message)), ms);
    let timeout = carrier.openBoundMs
      ? bound("Opening the core timed out", carrier.openBoundMs)
      : bound("Core welcome timed out", WELCOME_BOUND_MS);
    void carrier
      .open(client.handlers)
      .then(() => {
        if (carrier.openBoundMs && !client.failure) {
          clearTimeout(timeout);
          timeout = bound("Core welcome timed out", WELCOME_BOUND_MS);
        }
        const sent = client.send(hello);
        if (!client.failure) early?.ask(client);
        return sent;
      })
      .catch((error: unknown) => client.fail(asError(error)));
    try {
      await signal.promise;
      return client;
    } finally {
      clearTimeout(timeout);
    }
  }

  get welcome(): Wire["welcome"] {
    const welcome = this.negotiated ?? this.early?.after;
    if (!welcome) throw new Error("Core has not negotiated a session");
    return welcome;
  }

  onEvent(listener: Listener<EventFrame>) {
    return listen(this.events, listener);
  }
  onData(listener: Listener<DataFrame>) {
    return listen(this.data, listener);
  }
  onResponse(listener: Listener<number>) {
    return listen(this.responses, listener);
  }

  onClose(listener: Listener<Error>) {
    if (this.failure) {
      listener(this.failure);
      return () => undefined;
    }
    return listen(this.closures, listener);
  }

  close() {
    this.fail(new ClosedHere("Core connection closed by client"));
  }

  /**
   * While held, a press is refused at once and has not gone out: nobody knows
   * whether the connection lives. Reads and the core's events go on (ADE-676).
   */
  hold(held: boolean) {
    this.held = held;
  }

  /** Apply attach/subscribe responses before the next frame can be delivered. */
  request<K extends RequestOperation>(
    op: K,
    args: Args<K>,
    accept?: Listener<Result<K>>,
    options?: RequestOptions<Result<K>>,
  ): Promise<Result<K>> {
    const due = performance.now() + ROOM_WAIT_MS;
    const ask = () => this.dispatch(op, args, undefined, accept, options, due);
    return options?.background || options?.read
      ? readWhenReady(
          ask,
          () => this.welcome.limits.max_inflight,
          due,
          options.signal,
        )
      : ask();
  }

  sendOperation<K extends Mutation>(
    op: K,
    saved: string,
    opId: string,
    signal?: AbortSignal,
  ): Promise<Result<K>> {
    const args: unknown = JSON.parse(saved);
    return this.dispatch(op, args, opId, undefined, { signal });
  }

  /** Submit a key without keeping a serialized copy for automatic replay. */
  submitAccountKey<K extends KeySubmission>(
    op: K,
    args: Args<K>,
    opId: string,
  ): Promise<Result<K>> {
    return this.dispatch(op, args, opId);
  }

  ack(args: Wire["ack"]): Promise<void> {
    return this.send({ t: "ntf", op: "stream.ack", args });
  }

  private dispatch<K extends Operation>(
    op: K,
    args: unknown,
    opId?: string,
    accept?: Listener<Result<K>>,
    options?: RequestOptions<Result<K>>,
    due = performance.now() + ROOM_WAIT_MS,
    next = false,
  ): Promise<Result<K>> {
    if (options?.signal?.aborted) return Promise.reject(cancelled());
    if (this.failure) return Promise.reject(unanswered(this.failure, false));
    if (this.held && (opId !== undefined || ACTS.has(op)))
      return Promise.reject(new ClosedHere("The core does not answer"));
    if (!this.negotiated && (opId !== undefined || !EARLY.has(op))) {
      this.report?.({
        operation: op,
        kind: "before_welcome",
        pending: this.pending.size,
      });
      return Promise.reject(
        new Error(`${op} has to wait for the core's welcome`),
      );
    }
    const max = this.welcome.limits.max_inflight;
    if (options?.background) {
      if (this.pending.size >= Math.max(1, max - FOREGROUND_PLACES))
        return Promise.reject(
          new BackgroundFull("Background request limit reached"),
        );
    } else if (this.pending.size >= max || (!next && this.waiting.size)) {
      if (performance.now() >= due)
        return Promise.reject(
          new CoreSilent("No answer while waiting for request room"),
        );
      return this.waitForRoom(
        () => this.dispatch(op, args, opId, accept, options, due, true),
        due,
        options?.signal,
      );
    }
    const id = this.nextId;
    this.nextId = (id + 1) >>> 0;
    if (this.pending.has(id)) {
      this.report?.({
        operation: op,
        kind: "request_id_in_use",
        pending: this.pending.size,
      });
      return Promise.reject(new Error("Core request id still in use"));
    }

    const signal = deferred<Result<K>>();
    let abandoned = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const clearWait = () => {
      clearTimeout(timer);
      options?.signal?.removeEventListener("abort", abortRead);
    };
    const reject = (error: Error) => {
      clearWait();
      signal.reject(error);
    };
    const abortRead = () => {
      abandoned = true;
      reject(cancelled());
    };
    const request: Pending = {
      op,
      started: performance.now(),
      sent: false,
      settle: (response, pending) => {
        clearWait();
        if (abandoned) {
          if (response.ok) options?.late?.(response.result as Result<K>);
          return;
        }
        if (!response.ok) {
          const error = new CoreError(response.error);
          this.report?.({
            operation: op,
            kind: "core_error",
            error,
            pending,
          });
          signal.reject(error);
          return;
        }
        // The envelope is checked at ingress. The operation schema determines
        // the result type once the response id has been matched.
        const result = response.result as Result<K>;
        try {
          accept?.(result);
          signal.resolve(result);
        } catch (error) {
          this.report?.({
            operation: op,
            kind: "reply_handler",
            pending,
          });
          signal.reject(error);
        }
      },
      reject,
    };
    this.pending.set(id, request);
    if (options?.read || options?.background)
      options.signal?.addEventListener("abort", abortRead, { once: true });
    this.reportPressure(op, request.started);
    void this.send(
      {
        t: "req",
        id,
        op,
        args,
        ...(opId ? { op_id: opId } : {}),
      },
      () => {
        if (options?.signal?.aborted) {
          this.pending.delete(id);
          reject(cancelled());
          this.admitWaiting();
          return false;
        }
        request.sent = true;
        if (!options?.background && options?.slow)
          timer = setTimeout(
            () => options.slow?.(new CoreSilent(`No answer to ${op}`)),
            SLOW_REPLY_MS,
          );
      },
    ).catch((error: unknown) => {
      if (this.pending.has(id) && !this.failure)
        this.report?.({
          operation: op,
          kind: "request_frame",
          pending: this.pending.size,
        });
      this.pending.delete(id);
      reject(asError(error));
      this.admitWaiting();
    });
    return signal.promise;
  }

  private waitForRoom<T>(
    start: () => Promise<T>,
    due: number,
    signal?: AbortSignal,
  ) {
    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(
        () =>
          entry.reject(
            new CoreSilent("No answer while waiting for request room"),
          ),
        Math.max(0, due - performance.now()),
      );
      const abort = () => entry.reject(cancelled());
      const remove = () => {
        this.waiting.delete(entry);
        clearTimeout(timer);
        signal?.removeEventListener("abort", abort);
      };
      const entry: Waiting = {
        start() {
          remove();
          if (performance.now() < due) void start().then(resolve, reject);
          else
            reject(new CoreSilent("No answer while waiting for request room"));
        },
        reject(error) {
          remove();
          reject(error);
        },
      };
      this.waiting.add(entry);
      signal?.addEventListener("abort", abort, { once: true });
    });
  }

  private admitWaiting() {
    for (const entry of this.waiting) {
      if (this.pending.size >= this.welcome.limits.max_inflight) return;
      entry.start();
    }
  }

  private reportPressure(operation: Operation, now: number) {
    if (
      !this.report ||
      this.pending.size < PRESSURE_START ||
      now - this.lastPressure < PRESSURE_INTERVAL_MS
    )
      return;
    this.lastPressure = now;
    const byOperation = new Map<Operation, Occupant>();
    for (const { op, started } of this.pending.values()) {
      const age = Math.max(0, Math.floor(now - started));
      const previous = byOperation.get(op);
      if (previous) {
        previous.count += 1;
        previous.oldestMs = Math.max(previous.oldestMs, age);
      } else byOperation.set(op, { operation: op, count: 1, oldestMs: age });
    }
    this.report({
      kind: "request_pressure",
      operation,
      pending: this.pending.size,
      occupants: [...byOperation.values()],
    });
  }

  private send(
    frame: ClientFrame,
    sending?: () => false | void,
  ): Promise<void> {
    if (this.failure) return Promise.reject(this.failure);
    const limit = this.negotiated?.limits.max_frame_bytes ?? PREFACE_LIMIT;
    let text: string;
    try {
      text = JSON.stringify(frame);
      if (utf8.encode(text).byteLength > limit)
        throw new Error("IPC request exceeds the negotiated limit");
    } catch (error) {
      return Promise.reject(error);
    }
    const sent = this.sends.then(async () => {
      if (this.failure) throw this.failure;
      if (sending?.() === false) return;
      await this.carrier.send(text);
    });
    this.sends = sent.catch((error: unknown) => this.fail(asError(error)));
    return sent;
  }

  private receive(message: Incoming) {
    if (this.failure) return;
    try {
      const limit = this.negotiated?.limits.max_frame_bytes ?? PREFACE_LIMIT;
      if (typeof message !== "string") {
        if (!this.negotiated) throw new Error("Binary data before welcome");
        const frame = decodeDataFrame(message, limit);
        for (const listener of this.data) listener(frame);
        return;
      }
      const frame = decodeServerFrame(message, limit);
      if (frame.t === "bye") {
        this.fail(new CoreBye(frame));
      } else if (!this.negotiated) {
        if (frame.t !== "welcome") throw new Error("Core frame before welcome");
        this.carrier.setFrameLimit?.(frame.limits.max_frame_bytes);
        this.negotiated = frame;
        this.early?.welcomed(frame);
        this.handshake?.resolve(frame);
        this.handshake = undefined;
      } else if (frame.t === "res") {
        const request = this.pending.get(frame.id);
        if (!request) throw new Error("Core response for unknown request id");
        const pending = this.pending.size;
        this.pending.delete(frame.id);
        // A response fences subscriptions active before that response. A
        // subscription created by this same response starts at its own cursor.
        try {
          for (const listener of this.responses) listener(frame.ev);
        } catch (error) {
          this.report?.({
            operation: request.op,
            kind: "reply_handler",
            pending,
          });
          request.reject(asError(error));
          throw error;
        }
        request.settle(frame, pending);
        this.admitWaiting();
      } else if (frame.t === "evt") {
        for (const listener of this.events) listener(frame);
      } else {
        throw new Error("Unexpected second core welcome");
      }
    } catch (error) {
      this.fail(asError(error));
    }
  }

  private fail(error: Error) {
    if (this.failure) return;
    this.failure = error;
    this.handshake?.reject(error);
    this.handshake = undefined;
    for (const request of this.pending.values()) {
      if (error instanceof CoreBye)
        this.report?.({
          operation: request.op,
          kind: "core_bye",
          pending: this.pending.size,
        });
      request.reject(unanswered(error, request.sent));
    }
    this.pending.clear();
    for (const waiting of this.waiting)
      waiting.reject(unanswered(error, false));
    this.carrier.close();
    for (const listener of this.closures) listener(error);
    this.events.clear();
    this.data.clear();
    this.responses.clear();
    this.closures.clear();
  }
}

/** What a request is told when the connection ends; `cut`: it had gone out. */
function unanswered(ended: Error, cut: boolean): Error {
  // A goodbye of the core says why by its code.
  if (ended instanceof CoreBye) return ended;
  if (ended instanceof ClosedHere)
    return cut ? new ClosedHere(ended.message, true) : ended;
  return new RequestLost(ended.message, cut);
}

function asError(error: unknown): Error {
  return error instanceof Error ? error : new Error(String(error));
}
