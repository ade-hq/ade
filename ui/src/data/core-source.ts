// The core-backed ProjectsSource: the desktop window's projects and worktrees
// from `project.list`/`worktree.list` state, kept live by one
// `events.subscribe` (core-ipc.md 7.4), and the core's actions on them.
import { createMemo, createSignal, untrack } from "solid-js";
import { shownRoleTitle } from "../team/role-titles";
import { showLocalIcons } from "../clients/marks";
import { nameAccounts } from "../core/comes-back";
import { readStoreStartup, type StoreStartup } from "../core/store-diagnostics";
import type { ShutdownReady } from "../ipc/carriers";
import {
  ClosedHere,
  CoreClient,
  CoreError,
  CoreSilent,
  type EarlyReads,
  prepareOperation,
  RequestLost,
} from "../ipc/client";
import { createCoreStore, offersAccounts, offersControl } from "../ipc/store";
import type { Args, Mutation, RequestOperation, Result } from "../ipc/wire";
import type {
  Common_AdapterRole,
  Common_ControlAvailability,
  Common_Project,
  Common_Worktree,
  Projects_ci_status,
  Session_status_result,
  Session_CloseBehavior,
  Session_RestoreEntry,
  Wire,
} from "../ipc/wire.generated";
import {
  buildRemedy,
  singleAgentMode,
  type AccountActions,
  type ControlActions,
  type ControlState,
  type CoreActions,
  type CreationActions,
  type CoreConnection,
  type DesktopBuild,
  type Project,
  type ProjectsSource,
  type Repository,
  type RestartState,
  type Worktree,
} from "./projects-source";
import { CoreNotReady, startReason } from "./start-reason";
import { probe, timed } from "../ade-1238";
import {
  ownerStandingMail,
  ownerTerminalMail,
  usesUnreadWait,
} from "../waiting/unread";

export { CoreNotReady };

/**
 * The id right after `id` in the core's order of message ids (lower-case
 * hex UUIDs compared as text): `mail.list` lists the ids below `before`, so
 * its first message is `id` itself. Null past the last id.
 */
export function nextId(id: string): string | null {
  const hex = "0123456789abcdef";
  const chars = [...id];
  for (let at = chars.length - 1; at >= 0; at -= 1) {
    const digit = hex.indexOf(chars[at] ?? "");
    if (digit < 0) continue;
    if (digit < 15) {
      chars[at] = hex[digit + 1] ?? "";
      return chars.join("");
    }
    chars[at] = "0";
  }
  return null;
}

export function toProject(project: Common_Project): Project {
  const { worktrees, terminals } = project.summary;
  return {
    id: project.id,
    key: project.key,
    name: project.name,
    path: project.path,
    canonical_path: project.canonical_path,
    ...(project.sandbox ? { sandbox: project.sandbox } : {}),
    ...(project.paused ? { paused: project.paused } : {}),
    ...(project.agent_mode ? { agent_mode: project.agent_mode } : {}),
    ...(project.terminal_history_lines !== undefined
      ? { terminal_history_lines: project.terminal_history_lines }
      : {}),
    ...(project.creation && project.creation.state !== "done"
      ? { creation: project.creation }
      : {}),
    default_branch: project.default_branch,
    state: project.state,
    summary: {
      worktrees: {
        total: worktrees.total,
        sibling: worktrees.sibling,
        external: worktrees.external,
        missing: worktrees.missing,
      },
      terminals: { running: terminals.running },
    },
  };
}

export function toWorktree(worktree: Common_Worktree): Worktree {
  return {
    id: worktree.id,
    project_id: worktree.project_id,
    path: worktree.path,
    location: worktree.location,
    task: worktree.task,
    branch: worktree.branch,
    ...(worktree.head ? { head: worktree.head } : {}),
    state: worktree.state,
    ...(worktree.pinned_at ? { pinned: true } : {}),
    created_at: worktree.created_at,
  };
}

const locationOrder = { main: 0, sibling: 1, external: 2 } as const;

/** One project's worktrees: the main worktree first, then by location and path. */
export function projectWorktrees(
  worktrees: readonly Common_Worktree[],
  projectId: string,
): Worktree[] {
  return worktrees
    .filter((worktree) => worktree.project_id === projectId)
    .map(toWorktree)
    .sort(
      (a, b) =>
        locationOrder[a.location] - locationOrder[b.location] ||
        (a.path < b.path ? -1 : a.path > b.path ? 1 : 0),
    );
}

/** Every field of a row, so that a new one cannot be left out of the comparison. */
const worktreeFields = Object.keys({
  id: 0,
  project_id: 0,
  path: 0,
  location: 0,
  task: 0,
  branch: 0,
  head: 0,
  state: 0,
  pinned: 0,
  created_at: 0,
} satisfies Record<keyof Worktree, 0>) as (keyof Worktree)[];

/**
 * `next` with the objects of `before`: a row that says what it said is the
 * object it was, and a list in which nothing changed is `before` itself
 * (ADE-1238). What reads a row then runs again only when that row changed,
 * whichever core sent the list and however often it was asked.
 */
export function keptWorktrees(
  before: readonly Worktree[] | undefined,
  next: readonly Worktree[],
): readonly Worktree[] {
  if (!before) return next;
  const known = new Map(before.map((item) => [item.id, item]));
  let same = before.length === next.length;
  const list = next.map((item, index) => {
    const was = known.get(item.id);
    const kept =
      was && worktreeFields.every((field) => was[field] === item[field])
        ? was
        : item;
    if (kept !== before[index]) same = false;
    return kept;
  });
  return same ? before : list;
}

/** Projects in the order the owner reads them: by name, then path. */
export function projectList(projects: readonly Common_Project[]): Project[] {
  return projects
    .map(toProject)
    .sort(
      (a, b) =>
        a.name.localeCompare(b.name, "ru") ||
        (a.path < b.path ? -1 : a.path > b.path ? 1 : 0),
    );
}

export interface CoreSourceOptions {
  /** With `early`, a connection may ask for it right behind its hello. */
  connect: (
    early?: EarlyReads,
    onPreviousCore?: (waiting: boolean) => void,
  ) => Promise<CoreClient>;
  /** The welcome of the last connection, where the page before this one kept it. */
  known?: Wire["welcome"];
  listRepositories: (root: string) => Promise<readonly Repository[]>;
  /** Waits between attempts; tests replace it. */
  wait?: (ms: number, cancel: Promise<void>) => Promise<void>;
  /** This window's build and its sibling core's (ADE-10r); without it the window never reports a mismatch. */
  desktopBuild?: () => Promise<DesktopBuild>;
  /** Stops the core and starts its sibling (the desktop bridge's `core_restart`). */
  restartCore?: (send: (status: ShutdownReady | null) => void) => Promise<void>;
  /** How long a restart waits for the replacement's first answer. */
  restartBoundMs?: number;
  /** Keeps why there is no core, once per change; the desktop writes its log. */
  recordReason?: (reason: string) => void;
}

export interface CoreSource extends ProjectsSource {
  readonly core: CoreActions;
  currentClient(): CoreClient | undefined;
  /**
   * A project's roles as the `roles` topic keeps them, the removed ones left
   * out; null while this connection does not follow that topic.
   */
  liveRoles?(projectId: string): readonly Common_AdapterRole[] | null;
  projectCi(projectId: string): Promise<Result<"project.ci">>;
  projectCiUpdates(): ReadonlyMap<string, Projects_ci_status>;
  /**
   * The page has come back and its connection has not answered yet (ADE-676):
   * the pages show it as connecting and a press is refused. Nothing is closed,
   * and `false` takes it back.
   */
  doubt(on: boolean): void;
  /**
   * Another window of the browser has the connection (ADE-748); `takeOver`
   * brings it here, undefined ends it. The pages keep what they read last for
   * as long as that holds, and say that it stands still.
   */
  elsewhere(takeOver: (() => void) | undefined): void;
  /** Another window has the connection, or this one is only getting it back. */
  waits(): boolean;
  /** Refuses what a press asks for, on this connection and the next (ADE-748). */
  refuseActs(on: boolean): void;
  /** Connects; the window calls it after it reported ready. */
  start(): void;
  stop(): void;
}

/**
 * How long the pages keep what they read last once this side has closed its
 * connection, as a phone's page does when it comes back from the background
 * (ADE-658). With a round trip of 300 ms everything is read again in 3.3 s.
 */
const HELD_VALUES_MS = 4_000;

/** The feature of the creation operations (core-ipc 15.1). */
const CREATE_FEATURE = "create_project";

/**
 * How long a core that keeps answering `starting` may take to become ready.
 * It answers all through the backup and migration of its store, which a first
 * start after an update may spend minutes on, so only a start that does not
 * end at all comes to this.
 */
const READY_BOUND_MS = 600_000;
/**
 * How long the core may take to answer `core.status`. It answers from memory,
 * while its store migrates too, so a longer silence is no slow start.
 */
const STATUS_BOUND_MS = 30_000;
/** How often a window looks whether the core has opened a store that was held. */
const HELD_STORE_PAUSE_MS = 2_000;
/** The same for the first snapshot, which is larger and may cross a phone's link. */
const SNAPSHOT_BOUND_MS = 60_000;
/** A connection that held this long was a working one: its end is news again. */
const HELD_MS = 60_000;
/**
 * How long a restart waits for the replacement's first answer. From then on
 * the limits above hold, as for any core that is starting.
 */
const RESTART_BOUND_MS = 60_000;

/** A restart whose replacement did not come up as this window's build. */
export class RestartIncomplete extends Error {
  constructor(
    readonly reason: "timeout" | "other_build",
    readonly build: string | null,
  ) {
    super(
      reason === "timeout"
        ? "The replacement core did not connect in time"
        : `The replacement core reports build ${build ?? "none"}`,
    );
  }
}

function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((accept) => {
    resolve = accept;
  });
  return { promise, resolve };
}

/** The answer, or `CoreSilent` when it does not come in time. */
async function answered<T>(
  what: string,
  ms: number,
  answer: Promise<T>,
): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const silence = new Promise<never>((_, reject) => {
    timer = setTimeout(
      () => reject(new CoreSilent(`${what} timed out after ${ms / 1000} s`)),
      ms,
    );
  });
  try {
    return await Promise.race([answer, silence]);
  } finally {
    clearTimeout(timer);
  }
}

function delay(ms: number, cancel: Promise<void>): Promise<void> {
  return new Promise((resolve) => {
    const timer = setTimeout(resolve, ms);
    void cancel.then(() => {
      clearTimeout(timer);
      resolve();
    });
  });
}

/** Each connection shares only the request in flight for these arguments. */
function pendingAccountReads<T>() {
  type Read = {
    revision: number;
    answer: Promise<T>;
    next?: Promise<T>;
  };
  const connections = new WeakMap<CoreClient, Map<string, Read>>();
  return function read(
    connection: CoreClient,
    key: string,
    revision: () => number,
    send: () => Promise<T>,
    check: () => void,
  ): Promise<T> {
    let reads = connections.get(connection);
    if (!reads) {
      reads = new Map();
      connections.set(connection, reads);
    }
    const stamp = revision();
    const pending = reads.get(key);
    if (pending) {
      if (pending.revision === stamp) return pending.answer;
      // Let the old read settle, even on refusal. Take the new revision when
      // the single follow-up request is sent.
      const refresh = () => {
        check();
        return read(connection, key, revision, send, check);
      };
      return (pending.next ??= pending.answer.then(refresh, refresh));
    }
    const active = reads;
    const answer = send().finally(() => active.delete(key));
    reads.set(key, { revision: stamp, answer });
    return answer;
  };
}

export function createCoreSource(options: CoreSourceOptions): CoreSource {
  const store = createCoreStore(
    { topics: ["core", "projects", "worktrees", "terminals", "operations"] },
    { accounts: true, control: true, usage: true },
  );
  const wait = options.wait ?? delay;
  const [connection, setConnection] = createSignal<CoreConnection>({
    state: "connecting",
    last: null,
  });
  const [waitingForPreviousCore, setPreviousCoreWait] = createSignal(false);
  const [doubted, setDoubted] = createSignal(false);
  const [elsewhere, setElsewhere] = createSignal<(() => void) | undefined>(
    undefined,
  );
  /** The same, for what runs before the signal is read again. */
  let givenAway = false;
  /** That, and the time until this window is connected again or has failed to. */
  let unconnected = false;
  /** What the pages see: a live connection in doubt is one that connects. */
  const seen = (): CoreConnection => {
    const now = connection();
    const takeOver = elsewhere();
    if (takeOver)
      return { state: "connecting", last: null, elsewhere: takeOver };
    return now.state === "live" && doubted()
      ? { state: "connecting", last: null }
      : now;
  };
  const [startupStore, setStartupStore] = createSignal<StoreStartup | null>(
    null,
  );
  const [root, setRoot] = createSignal<string | null>(null);
  const [closeBehavior, setCloseBehavior] =
    createSignal<Session_CloseBehavior>();
  const [restoreSummary, setRestoreSummary] = createSignal<
    readonly Session_RestoreEntry[]
  >([]);
  const [restoredRoles, setRestoredRoles] = createSignal<
    readonly Session_RestoreEntry[]
  >([]);
  const [worktreeSandbox, setWorktreeSandbox] =
    createSignal<NonNullable<Session_status_result["sandbox"]>["worktree"]>();
  /** Counts the reads of `core.status` in the order in which they are asked. */
  let closeReads = 0;
  let closeShown = 0;
  /** Whether the summary still lacks agents; undefined before the first answer of a connection. */
  let restorePending: boolean | undefined;
  /** Taken as the read is asked: an answer that a later read has overtaken changes nothing. */
  function closeStatusRead() {
    const read = ++closeReads;
    return (status: Session_status_result) => {
      if (read < closeShown) return;
      closeShown = read;
      restorePending = status.restore_pending ?? false;
      setWorktreeSandbox(status.sandbox?.worktree);
      setCloseBehavior(status.close_behavior);
      setRestoreSummary(status.restore_summary ?? []);
      if (status.restore_summary) setRestoredRoles(status.restore_summary);
    };
  }
  /** The person has put the summary away, so no read from before that brings it back. */
  function clearRestoreSummary() {
    closeShown = ++closeReads;
    setRestoreSummary([]);
  }
  /**
   * The core is ready before it knows of every agent of the last window: it
   * still asks some accounts for their limits (core-ipc.md 4.10).
   */
  async function readRestored(connected: CoreClient) {
    const keep = closeStatusRead();
    try {
      const status = await connected.request("core.status", {}, undefined, {
        background: true,
        read: true,
      });
      if (client === connected) keep(status);
    } catch {
      // The connection has ended, or the next event reads it again.
    }
  }
  const projectsRoot = () => store.core()?.projects_root ?? root();
  const [desktop, setDesktop] = createSignal<DesktopBuild | null>(null);
  // The connected core's `welcome.core.build`; null when it names none (a core before ADE-10r).
  const [coreBuild, setCoreBuild] = createSignal<string | null>(null);
  const [restart, setRestart] = createSignal<RestartState>({ step: "idle" });
  const [shutdownReady, setShutdownReady] = createSignal<ShutdownReady | null>(
    null,
  );
  // control.md 3.3: what `core.status` says of role control; null for a core
  // before CT-1, which names nothing.
  const [controlOffer, setControlOffer] =
    createSignal<Common_ControlAvailability | null>(null);
  // Whether the last welcome offered role control. A dropped connection says
  // nothing about it, so only the next welcome changes it.
  const [roleControl, setRoleControl] = createSignal(false);
  // A replacement can report a degraded store before it can serve subscriptions.
  let replacement:
    | {
        own: string;
        settle: (failure: Error | null) => void;
        /** It did connect, though it may still be starting. */
        answered: boolean;
        /** Ends the wait for its first answer. */
        timer?: ReturnType<typeof setTimeout>;
      }
    | undefined;

  async function readDesktop(): Promise<DesktopBuild | null> {
    if (!options.desktopBuild) return null;
    try {
      const build = await options.desktopBuild();
      setDesktop(build);
      return build;
    } catch {
      return null;
    }
  }
  /**
   * The owner's own client icons (core-ipc 14), asked for once per
   * connection. A core without them, or a failed read, leaves the marks ADE
   * ships.
   */
  async function readClientIcons(connected: CoreClient): Promise<void> {
    if (!connected.welcome.features.includes("accounts")) {
      showLocalIcons([]);
      return;
    }
    try {
      const { icons } = await connected.request("account.client_icons", {});
      if (client === connected) showLocalIcons(icons);
    } catch {
      if (client === connected) showLocalIcons([]);
    }
  }
  /** The creations the core keeps (projects.md 2.6), once per connection. */
  async function readCreations(connected: CoreClient): Promise<void> {
    if (!connected.welcome.features.includes(CREATE_FEATURE)) return;
    try {
      const { creations } = await connected.request("project.list", {});
      if (client === connected) store.listedCreations(creations ?? []);
    } catch {
      // The events still bring every creation that changes from now on.
    }
  }
  let client: CoreClient | undefined;
  let inDoubt = false;
  let refusing = false;
  const holdActs = () => client?.hold(inDoubt || refusing);
  /**
   * The connection the pages show and ask: the live one, and for a while the
   * one this side closed (ADE-658). Its values stay as they were read, and
   * whatever is asked of it is refused at once.
   */
  const [shown, setShown] = createSignal<CoreClient | undefined>(undefined);
  /** The connection the pages' own reads go to; on a return, before it is shown. */
  const [asked, setAsked] = createSignal<CoreClient | undefined>(undefined);
  let held: ReturnType<typeof setTimeout> | undefined;
  function holdValues() {
    clearTimeout(held);
    if (!givenAway) held = setTimeout(() => show(undefined), HELD_VALUES_MS);
  }
  function show(connected: CoreClient | undefined) {
    clearTimeout(held);
    setShown(() => connected);
    setAsked(() => connected);
  }
  /** The welcome of the last live connection, at first of the page before. */
  let known = options.known;
  /**
   * What a return to that core asks at once, behind the hello where the
   * connection can (ADE-661). It counts only if the same core answers, its
   * status says ready and the subscription is accepted; otherwise everything
   * goes on as if it had not been asked.
   */
  let ahead:
    | {
        client: CoreClient;
        status: Promise<Session_status_result>;
        keep: ReturnType<typeof closeStatusRead>;
        subscription: ReturnType<typeof store.connect>;
        /** Whether the subscription was accepted. */
        accepted: Promise<boolean>;
        settle: (accepted: boolean) => void;
      }
    | undefined;
  function askAhead(connected: CoreClient) {
    let settle!: (accepted: boolean) => void;
    const accepted = new Promise<boolean>((resolve) => {
      settle = resolve;
    });
    const keep = closeStatusRead();
    const status = connected.request("core.status", {});
    // It is read once the connection stands, if it ever does.
    status.catch(() => undefined);
    ahead = {
      client: connected,
      status,
      keep,
      subscription: store.connect(connected),
      accepted,
      settle,
    };
    setAsked(() => connected);
  }
  /** The core this page was live on, as its welcome names it, and ready. */
  const isKnown = ({ core }: Wire["welcome"]) =>
    core.state === "ready" && core.instance_id === known?.core.instance_id;
  /** What the hello of a return carries behind it. */
  function early(): EarlyReads | undefined {
    if (!known) return;
    const after = known;
    return {
      after,
      ask: askAhead,
      welcomed(welcome) {
        // The topics were chosen by the features of the session before.
        const same =
          isKnown(welcome) && welcome.features.join() === after.features.join();
        if (!same) dropAhead();
      },
    };
  }
  function dropAhead() {
    if (!ahead) return;
    ahead.settle(false);
    ahead = undefined;
    store.disconnect();
    setAsked(() => untrack(shown));
  }
  async function pageRead<T>(
    read: (connected: CoreClient) => Promise<T>,
  ): Promise<T> {
    const first = ahead;
    if (!first) return read(live());
    const answer = read(first.client);
    // Its refusal, too, waits for the subscription.
    answer.catch(() => undefined);
    if (!(await first.accepted)) throw new CoreNotReady("disconnected");
    return answer;
  }
  let started = false;
  let stopped = false;
  let everLive = false;
  // True from the first snapshot on; the lists in the store stay known after
  // a disconnect, until the next snapshot replaces them.
  const [snapshotKnown, setSnapshotKnown] = createSignal(false);
  const firstLive = deferred();
  let wake = deferred();

  function requireCurrent(connected: CoreClient) {
    if (stopped || client !== connected) throw new CoreNotReady("disconnected");
  }

  async function readStartup(connected: CoreClient): Promise<{
    status: Session_status_result;
    keepCloseStatus: ReturnType<typeof closeStatusRead>;
  }> {
    const deadline = Date.now() + READY_BOUND_MS;
    let asked = ahead;
    for (let pause = 100; ; pause = Math.min(pause * 2, 1_000)) {
      requireCurrent(connected);
      const keepCloseStatus = asked?.keep ?? closeStatusRead();
      const status = await answered(
        "core.status",
        STATUS_BOUND_MS,
        asked?.status ?? connected.request("core.status", {}),
      );
      asked = undefined;
      requireCurrent(connected);
      if (status.core.state !== "ready") dropAhead();
      setStartupStore(readStoreStartup(status));
      // A core of another build may still answer: that is not the replacement.
      if (
        replacement &&
        connected.welcome.core.build === replacement.own &&
        status.core.state !== "stopping"
      ) {
        replacement.answered = true;
        clearTimeout(replacement.timer);
      }
      if (status.core.state === "ready" || status.core.state === "degraded")
        return { status, keepCloseStatus };
      if (status.core.state !== "starting" || Date.now() > deadline)
        throw new CoreNotReady(status.core.state);
      await wait(pause, wake.promise);
    }
  }

  // Why there is no core, until there is one.
  let last: { error: unknown } | null = null;
  let recorded: string | undefined;
  /** An orderly stop and a try still under way are no reasons to keep. */
  function record(error: unknown) {
    const { cause, detail } = startReason(error);
    if (cause === "stopped" || cause === "pending") return;
    const reason = `${cause}: ${detail}`;
    if (reason === recorded) return;
    recorded = reason;
    options.recordReason?.(reason);
  }

  async function run() {
    for (let attempt = 0; !stopped; attempt++) {
      setConnection({ state: "connecting", last });
      let connected: CoreClient | undefined;
      let ended: Error | undefined;
      let liveSince: number | undefined;
      let opening = true;
      try {
        connected = await options.connect(early(), (waiting) => {
          if (opening && !stopped) setPreviousCoreWait(waiting);
        });
        opening = false;
        setPreviousCoreWait(false);
        if (stopped) {
          connected.close();
          return;
        }
        client = connected;
        holdActs();
        const current = connected;
        const lost = new Promise<Error>((resolve) => {
          current.onClose((error) => {
            ended = error;
            if (client === current) {
              client = undefined;
              setStartupStore(null);
            }
            resolve(error);
          });
        });
        // Another core knows nothing of what the last one said.
        if (
          untrack(shown)?.welcome.core.instance_id !==
          connected.welcome.core.instance_id
        )
          show(undefined);
        restorePending = undefined;
        const liveRestoreChecks = current.welcome.features.includes(
          "restore_next_check_at",
        );
        if (
          liveRestoreChecks ||
          current.welcome.features.includes("restore_limit_unknown")
        )
          current.onEvent((event) => {
            if (
              event.name === "core.updated" &&
              event.data.core.state === "ready" &&
              (liveRestoreChecks || restorePending !== false)
            )
              void readRestored(current);
          });
        if (liveRestoreChecks)
          current.onEvent((event) => {
            if (event.name !== "terminal.updated") return;
            const terminal = event.data.terminal;
            if (
              restoreSummary().some(
                (entry) =>
                  entry.terminal_id === terminal.id &&
                  entry.generation < terminal.generation &&
                  entry.next_check_at,
              )
            )
              void readRestored(current);
          });
        const build = connected.welcome.core.build ?? null;
        setCoreBuild(build);
        setRoleControl(offersControl(connected));
        if (!ahead && isKnown(connected.welcome)) askAhead(connected);
        const { status, keepCloseStatus } = await readStartup(connected);
        requireCurrent(connected);
        // A degraded replacement can serve its startup status. Project topics
        // and live actions have to wait for a ready core.
        if (status.core.state !== "degraded") {
          setRoot(status.projects_root);
          setControlOffer(status.control ?? null);
          keepCloseStatus(status);
          // The snapshot can defer the UI's signal updates while views reload.
          const subscription = await answered(
            "events.subscribe",
            SNAPSHOT_BOUND_MS,
            ahead?.subscription ?? store.connect(connected),
          );
          requireCurrent(connected);
          if (!subscription.ok)
            throw (
              subscription.error ?? new Error("The core subscription failed")
            );
          everLive = true;
          setSnapshotKnown(true);
          last = null;
          liveSince = Date.now();
          known = connected.welcome;
          show(connected);
          unconnected = givenAway;
          setConnection({ state: "live" });
          ahead?.settle(true);
          ahead = undefined;
          // The event can have gone out between the status and the subscription.
          if (restorePending) void readRestored(connected);
          // A later healthy connection can supersede a completed restart's failure.
          if (
            !replacement &&
            restart().step === "failed" &&
            build === desktop()?.own
          )
            setRestart({ step: "idle" });
          firstLive.resolve();
          void readDesktop();
          void readClientIcons(connected);
          void readCreations(connected);
        }
        attempt = 0;
        const waiting = replacement;
        if (waiting)
          waiting.settle(
            build === waiting.own
              ? null
              : new RestartIncomplete("other_build", build),
          );
        if (status.store?.state === "locked")
          void followHeldStore(connected, lost);
        throw await lost;
      } catch (problem) {
        opening = false;
        setPreviousCoreWait(false);
        // What ended the connection says more than what then found it closed.
        const error =
          ended &&
          (problem instanceof CoreNotReady || problem instanceof RequestLost)
            ? ended
            : problem;
        connected?.close();
        inDoubt = false;
        setDoubted(false);
        dropAhead();
        if (client === connected) client = undefined;
        // The replacement did start, and then it failed: that is a window
        // without a core, whose own reason and tries say more.
        if (replacement?.answered) replacement.settle(null);
        if (stopped) return;
        const retryInMs = Math.min(10_000, 1_000 * 2 ** Math.min(attempt, 4));
        if (error instanceof ClosedHere) {
          // Such as a phone's page that went to the background.
          if (liveSince !== undefined) holdValues();
          setConnection({ state: "connecting", last });
        } else {
          show(undefined);
          unconnected = givenAway;
          // Another try still under way hides why the one before it failed.
          if (!last || startReason(error).cause !== "pending") last = { error };
          if (liveSince !== undefined && Date.now() - liveSince > HELD_MS)
            recorded = undefined;
          record(error);
          setConnection({ state: "failed", error: last.error, retryInMs });
        }
        await wait(retryInMs, wake.promise);
        wake = deferred();
      }
    }
  }

  /**
   * The core opens a held store by itself once it is free (core-ipc 6.2). The
   * window then connects anew, as after «Reconnect».
   */
  async function followHeldStore(connected: CoreClient, lost: Promise<Error>) {
    const ended = lost.then(() => undefined);
    for (;;) {
      await wait(HELD_STORE_PAUSE_MS, ended);
      if (client !== connected) return;
      try {
        const status = await answered(
          "core.status",
          STATUS_BOUND_MS,
          connected.request("core.status", {}),
        );
        if (client !== connected) return;
        if (status.store?.state === "locked") continue;
      } catch {
        // No answer: a new connection finds out why.
        if (client !== connected) return;
      }
      connected.close();
      wake.resolve();
      return;
    }
  }

  function live(): CoreClient {
    if (!client || connection().state !== "live")
      throw new CoreNotReady("disconnected");
    return client;
  }

  /**
   * Without a connection the promise refuses, and nothing is thrown at once: a
   * page asks from its effects, and what they throw takes the whole page down.
   */
  async function ask<K extends RequestOperation>(
    op: K,
    args: Args<K>,
  ): Promise<Result<K>> {
    return live().request(op, args);
  }

  const hasLimitPolicy = (connected: CoreClient | undefined) =>
    connected?.welcome.features.includes("account_limit_policy") ?? false;

  function planConflict(revision: number): CoreError {
    return new CoreError({
      code: "conflict",
      message: "The project account plan changed. Reload it before saving.",
      details: { revision },
      admitted: false,
      retryable: true,
    });
  }

  const readProjectAccounts =
    pendingAccountReads<Result<"account.project.get">>();
  const readAccountResolve = pendingAccountReads<Result<"account.resolve">>();

  async function getProjectAccounts(
    projectId: string,
  ): Promise<Result<"account.project.get">> {
    const connected = live();
    return readProjectAccounts(
      connected,
      projectId,
      () => store.projectAccountReadStamp(projectId),
      () => connected.request("account.project.get", { project_id: projectId }),
      () => requireCurrent(connected),
    );
  }

  async function perform<K extends Mutation>(
    op: K,
    args: Args<K>,
    track?: (opId: string) => void,
  ): Promise<Result<K>> {
    const connected = live();
    const operation = prepareOperation(op, args);
    track?.(operation.opId);
    return operation.attempt(connected);
  }

  /**
   * Pending until the first snapshot; tracked, so the list follows events. It
   * does not follow the connection: the open page hangs on this list, and its
   * forms would ask again the moment the connection ends (ADE-658).
   */
  // ADE-1238: each project's list as it was read last, and the store's list it
  // was made from. The same store list gives the same answer without work.
  const lists = new Map<
    string,
    { of: readonly Common_Worktree[]; list: readonly Worktree[] }
  >();
  function worktreesOf(projectId: string): readonly Worktree[] {
    const of = store.worktrees();
    const last = lists.get(projectId);
    if (last?.of === of) return last.list;
    const list = keptWorktrees(last?.list, projectWorktrees(of, projectId));
    lists.set(projectId, { of, list });
    return list;
  }

  function whenLive<T>(read: () => T): Promise<T> {
    const value = read();
    snapshotKnown();
    if (everLive) return Promise.resolve(value);
    return firstLive.promise.then(() => untrack(read));
  }

  nameAccounts(
    (id) => store.accounts().find((account) => account.id === id)?.label,
  );
  const accounts: AccountActions = {
    localServerClient: () => core.terminalClient(),
    list: () => store.accounts(),
    async detect(rescan) {
      const prior = untrack(store.clientVersions);
      const result = await live().request(
        "account.detect",
        rescan ? { rescan: true } : {},
      );
      return {
        ...result,
        // Keep the detection result usable by mounted views as probes finish.
        get clients() {
          const versions = store.clientVersions();
          return result.clients.map((info) => {
            if (!info.program) return info;
            const key = `${info.client}:${info.program}`;
            const pushed = versions.get(key);
            return pushed && pushed !== prior.get(key)
              ? { ...info, version: pushed.version }
              : info;
          });
        },
      };
    },
    profileRecovery() {
      const connected = shown();
      if (
        connected?.welcome.principal.kind !== "owner" ||
        !connected.welcome.features.includes("account_profile_recovery")
      )
        return null;
      const current = () => {
        if (connected !== live()) throw new CoreNotReady("disconnected");
        return connected;
      };
      return {
        review: async (account_id) =>
          current().request("account.profile.review", { account_id }),
        cancel: async (review_id) =>
          current().request("account.profile.cancel", { review_id }),
        confirm: async (review_id) =>
          prepareOperation("account.profile.confirm", {
            review_id,
            accept_new_registration: true,
          }).attempt(current()),
      };
    },
    importPreview: (args) => ask("account.import.preview", args),
    importConfirm: (args) => ask("account.import.confirm", args),
    importCancel: (args) => ask("account.import.cancel", args),
    probeHome: (args) => ask("account.probe_home", args),
    ownSkills: () => ask("account.own_skills.get", {}),
    previewOwnSkills: (args) => ask("account.own_skills.preview", args),
    setOwnSkills: (args) => ask("account.own_skills.set", args),
    // An account was written, one came or went, or an agent opened or closed.
    ownSkillsRevision: () =>
      [
        store.projectionChanges(),
        store.dialogueResync(),
        ...store.accounts().map(({ id, label }) => `${id} ${label}`),
        ...store
          .terminals()
          .filter(({ state }) => state === "starting" || state === "running")
          .map(({ id }) => id),
      ].join("\n"),
    restoreProjection: (args) => ask("account.projection.resolve", args),
    applyProjection: (args) => ask("account.projection.apply", args),
    generatorOptions: (args) => ask("account.generator.get", args),
    generatorPreview: (args) => ask("account.generator.preview", args),
    generatorLayer: (args) => ask("account.generator.layer", args),
    register: (args, track) => perform("account.register", args, track),
    async create(args, track) {
      return (await perform("account.create", args, track)).account;
    },
    async update(args) {
      return (await live().request("account.update", args)).account;
    },
    async setDefault(accountId) {
      await live().request("account.set_default", { account_id: accountId });
    },
    async signIn(accountId, track) {
      const { terminal_id } = await perform(
        "account.sign_in",
        { account_id: accountId },
        track,
      );
      return terminal_id;
    },
    checkSignIn: (accountId) =>
      ask("account.check_sign_in", { account_id: accountId }),
    readLimits: (accountId) =>
      ask("account.read_limits", { account_id: accountId }),
    async sameAccount(accountId) {
      const { account } = await live().request("account.check_sign_in", {
        account_id: accountId,
        same_account: true,
      });
      return account;
    },
    installs: () => store.installs(),
    installsEpoch: () => store.installsEpoch(),
    async readInstall(client) {
      const stamp = store.installStamp(client);
      try {
        const { install } = await live().request("account.install.get", {
          client,
        });
        store.rememberInstall(install);
        return install;
      } catch (error) {
        if (error instanceof CoreError && error.code === "not_found") {
          // The core has no install of this client: one cached before a restart is gone.
          store.forgetInstall(client, stamp);
          return null;
        }
        throw error;
      }
    },
    async install(client, track) {
      const { install } = await perform("account.install", { client }, track);
      store.rememberInstall(install);
      return install;
    },
    async remove(accountId, track) {
      await perform("account.remove", { account_id: accountId }, track);
    },
    resolve: (args) => ask("account.resolve", args),
    startReads: {
      revision: store.accountResolveStamp,
      async resolve(args) {
        const connected = live();
        const { client, project_id, role_id, account_id } = args;
        return readAccountResolve(
          connected,
          JSON.stringify([client, project_id, role_id, account_id]),
          () => untrack(() => store.accountResolveStamp(client, project_id)),
          () => connected.request("account.resolve", args),
          () => requireCurrent(connected),
        );
      },
    },
    passiveModelOptions() {
      const connected = shown();
      if (
        !connected?.welcome.features.includes("account_model_catalog_passive")
      )
        return null;
      return async (args) => {
        if (connected !== live()) throw new CoreNotReady("disconnected");
        return connected.request("account.model_options", {
          ...args,
          passive: true,
        });
      };
    },
    async modelOptions(args) {
      const core = live();
      if (!core.welcome.features.includes("account_model_catalog")) {
        return { default_model: null, models: [], efforts: [] };
      }
      return core.request("account.model_options", args);
    },
    async refreshModelOptions(args) {
      return live().request("account.model_options_refresh", args);
    },
    shownConnection: shown,
    catalogueVersions: store.clientVersions,
    limitPolicy: {
      available: () => hasLimitPolicy(shown()),
      stamp: store.limitPolicyStamp,
      get: (projectId) =>
        ask(
          "account.limit_policy.get",
          projectId ? { project_id: projectId } : {},
        ),
      set: (args) => ask("account.limit_policy.set", args),
    },
    planAvailable: () =>
      untrack(shown)?.welcome.features.includes("account_plan") ?? false,
    planAllAvailable: () =>
      untrack(shown)?.welcome.features.includes("account_plan_all") ?? false,
    getPlan: (projectId) =>
      ask("account.plan.get", projectId ? { project_id: projectId } : {}),
    async savePlan(args) {
      const connected = live();
      if (args.project_id && args.plan && hasLimitPolicy(connected)) {
        const current = await connected.request("account.plan.get", {
          project_id: args.project_id,
        });
        requireCurrent(connected);
        if (current.revision !== args.revision || !current.plan)
          throw planConflict(current.revision);
        // The limit policy owns this field. The old plan revision still guards the rest.
        args = {
          ...args,
          plan: { ...args.plan, auto_move: current.plan.auto_move },
        };
      }
      return connected.request("account.plan.set", args);
    },
    previewPlan: (args) => ask("account.plan.preview", args),
    pageReads: {
      from: asked,
      getPlan: (project_id) =>
        pageRead((connected) =>
          connected.request(
            "account.plan.get",
            project_id ? { project_id } : {},
          ),
        ),
      previewPlan: (args) =>
        pageRead((connected) =>
          connected.request("account.plan.preview", args),
        ),
      resolve: (args) =>
        pageRead((connected) => connected.request("account.resolve", args)),
    },
    projectRevision: (projectId) =>
      Math.max(
        store.projectAccountChanges().get(projectId) ?? 0,
        hasLimitPolicy(shown()) ? store.limitPolicyStamp(projectId) : 0,
      ) || undefined,
    lastMoveEnd: (roleId) => store.moveEnds().get(roleId),
    getProject: getProjectAccounts,
    async setProject(args) {
      const connected = live();
      if (hasLimitPolicy(connected)) {
        const current = await connected.request("account.project.get", {
          project_id: args.project_id,
        });
        requireCurrent(connected);
        args = { ...args, auto_move: current.settings.auto_move };
      }
      return (await connected.request("account.project.set", args)).settings;
    },
  };

  const creation: CreationActions = {
    list: () => store.creations(),
    plan: (args) => ask("project.plan", args),
    create: async (args, opId) =>
      prepareOperation("project.create", args, opId).attempt(live()),
    chooseAccount: async (args, opId) =>
      prepareOperation("project.create_choose_account", args, opId).attempt(
        live(),
      ),
    async cancel(creationId) {
      const { creation } = await perform("project.create_cancel", {
        creation_id: creationId,
      });
      return creation;
    },
    async dismiss(creationId) {
      await live().request("project.creation_dismiss", {
        creation_id: creationId,
      });
    },
    live: () => seen().state === "live",
    roleControl,
    async outcome(opId) {
      return (await live().request("operation.get", { op_id: opId })).operation;
    },
  };

  const control: ControlActions = {
    rolesReady: store.rolesReady,
    approvals: store.approvals,
    approvalsRead: store.approvalsRead,
    rereadApprovals: store.rereadApprovals,
    async decide(approvalId, decision) {
      const { approval, letter } = await live().request(
        "control.approval.decide",
        { approval_id: approvalId, decision },
      );
      store.listedApprovals([approval]);
      return letter ? { ...approval, letter } : approval;
    },
    async readApproval(approvalId, projectId) {
      const { approvals } = await live().request(
        "control.approval.list",
        projectId === null ? {} : { project_id: projectId },
      );
      store.listedApprovals(approvals);
      return approvals.find((item) => item.id === approvalId);
    },
    async consents(projectId) {
      const { consents } = await live().request("control.overage.list", {
        project_id: projectId,
      });
      return consents;
    },
    async setConsent(projectId, accountId, allowed) {
      const { consents } = await live().request("control.overage.set", {
        project_id: projectId,
        account_id: accountId,
        allowed,
      });
      return consents;
    },
    sessions: store.sessions,
    async endSession(name) {
      await live().request("control.session.end", { name });
    },
    role: (roleId) => store.roles().find((role) => role.id === roleId)?.control,
    roleTitle: (roleId) => {
      const role = store.roles().find((role) => role.id === roleId);
      return role && shownRoleTitle(role);
    },
    localRoleSettings: () => client?.welcome.principal.kind === "owner",
    standingRole: (roleId) =>
      !!store.roles().find((role) => role.id === roleId)?.standing,
    async setRoleControl(args) {
      await live().request("role.set_control", args, ({ role }) =>
        store.rememberRole(role),
      );
    },
    recovery: (roleId) =>
      store.roles().find((role) => role.id === roleId)?.recovery,
    projectRoles: (projectId) =>
      store
        .roles()
        .filter(
          (role) => role.project_id === projectId && role.removed_at === null,
        )
        .map((role) => ({
          id: role.id,
          title: shownRoleTitle(role),
          duty: role.control?.set === "duty",
        })),
    async setRecovery(args) {
      await live().request("role.recovery.set", args, ({ role }) =>
        store.rememberRole(role),
      );
    },
    agentMode: (projectId) =>
      store.projects().find((project) => project.id === projectId)?.agent_mode,
    async setAgentMode(projectId, mode) {
      await live().request("project.set_agent_mode", {
        project_id: projectId,
        mode,
      });
    },
    account(accountId) {
      const account = store.accounts().find((item) => item.id === accountId);
      return (
        account && {
          label: account.label,
          client: account.client,
          kind: account.kind,
          overage: account.overage,
        }
      );
    },
  };

  /** control.md 3.3: offered only on a live connection that negotiated it. */
  function controlState(): ControlState | null {
    const connected = shown();
    const offer = controlOffer();
    if (!connected || !offer) return null;
    if (offer.available && offersControl(connected))
      return { offered: true, actions: control };
    return offer.available
      ? null
      : { offered: false, cause: offer.cause ?? null };
  }

  const features = () => shown()?.welcome.features ?? [];
  const unreadSets = createMemo(() => {
    const sets = new Map(
      store.roles().map((role) => [role.id, role.control?.set]),
    );
    const singleProjects = new Set(
      store
        .projects()
        .filter((project) => singleAgentMode(project, true))
        .map((project) => project.id),
    );
    // Single-agent projects can run without a role control snapshot.
    for (const terminal of store.terminals()) {
      const roleId = terminal.agent?.role_id;
      if (
        roleId &&
        terminal.project_id &&
        singleProjects.has(terminal.project_id) &&
        !sets.get(roleId)
      )
        sets.set(roleId, "agent");
    }
    return sets;
  });
  const terminalViews = createMemo(() => {
    const offered = features();
    const sets = unreadSets();
    const rolesPending = offered.includes("control") && !store.rolesReady();
    return store.terminals().map((terminal) => {
      const set = sets.get(terminal.agent?.role_id ?? "");
      return ownerTerminalMail(
        terminal,
        offered,
        set,
        rolesPending && !!terminal.agent && set === undefined,
      );
    });
  });
  const liveRoles = (projectId: string) => {
    const connected = shown();
    return connected && offersControl(connected) && store.rolesReady()
      ? store
          .roles()
          .filter((role) => role.project_id === projectId)
          .map((role) => ownerStandingMail(role, connected.welcome.features))
      : null;
  };
  const [memoryOffer, setMemoryOffer] = createSignal<{
    projectId: string;
    preview: Result<"project.memory_preview">;
  }>();
  let memoryOfferTurn = 0;
  function offerMemory(projectId: string) {
    const turn = ++memoryOfferTurn;
    setMemoryOffer(undefined);
    const connection = shown();
    if (
      connection?.welcome.principal.kind !== "owner" ||
      !connection.welcome.features.includes("project_memory_discovery")
    )
      return;
    void connection
      .request("project.memory_preview", { project_id: projectId })
      .then((preview) => {
        if (
          turn === memoryOfferTurn &&
          shown() === connection &&
          preview.files.some((file) => file.state === "suggested")
        ) {
          setMemoryOffer({ projectId, preview });
        }
      })
      .catch(() => {
        // The project's Settings can retry this optional search.
      });
  }
  const core: CoreActions = {
    memoryOffer,
    offerMemory,
    dismissMemoryOffer: (projectId) =>
      setMemoryOffer((open) =>
        open?.projectId === projectId ? undefined : open,
      ),
    unreadMailUsesWait: (roleId, state) =>
      usesUnreadWait(features(), unreadSets().get(roleId ?? ""), state),
    localModels: () => ask("local_models.get", {}),
    localModelsAction: (args) => ask("local_models.action", args),
    search: (args) => ask("search.query", args),
    async mail(projectId, id) {
      const before = nextId(id);
      if (!before) return null;
      const { messages } = await live().request("mail.list", {
        project_id: projectId,
        before,
        limit: 1,
      });
      return messages.find((message) => message.id === id) ?? null;
    },
    liveRoles,
    connection: seen,
    waitingForPreviousCore,
    coreState() {
      const startup = startupStore();
      if (startup) return startup.core;
      return connection().state === "live"
        ? (store.core()?.core.state ?? null)
        : null;
    },
    startupStore,
    cachedProjects: () =>
      snapshotKnown() ? projectList(store.projects()) : null,
    worktreeSandbox,
    retry() {
      if (startupStore()?.core === "degraded") client?.close();
      wake.resolve();
    },
    projectsRoot,
    closeBehavior,
    async setCloseBehavior(behavior) {
      const result = await live().request("core.set_close_behavior", {
        behavior,
      });
      setCloseBehavior(result.behavior);
    },
    async readCloseStatus(background = false, signal) {
      const keep = closeStatusRead();
      const status = await live().request("core.status", {}, undefined, {
        background,
        read: true,
        signal,
      });
      if (!signal?.aborted) keep(status);
    },
    runningRoleCount: () =>
      store
        .terminals()
        .filter(
          (terminal) =>
            terminal.agent &&
            (terminal.state === "running" || terminal.state === "starting"),
        ).length,
    async prepareWindowClose(restore = true) {
      const operation = prepareOperation(
        "core.prepare_window_close",
        restore ? {} : { restore },
      );
      const result = await operation.attempt(live());
      clearRestoreSummary();
      setRestoredRoles([]);
      return result;
    },
    heldWork: store.heldWork,
    async projectAgents(projectId, action) {
      const operation = prepareOperation(
        action === "stop_all"
          ? "project.agents.stop_all"
          : "project.agents.start_all",
        { project_id: projectId },
      );
      const result = await operation.attempt(live());
      await store.readHeldWork(projectId);
      return result;
    },
    async cancelWindowClose() {
      await live().request("core.cancel_window_close", {});
      await core.readCloseStatus();
    },
    restoreSummary,
    restoredRoles,
    async dismissRestoreSummary() {
      await live().request("core.dismiss_restore_summary", {});
      clearRestoreSummary();
    },
    async setProjectsRoot(path) {
      const { projects_root } = await live().request("core.set_projects_root", {
        path,
      });
      setRoot(projects_root);
    },
    skipFolderTrust: () => store.core()?.skip_folder_trust,
    async setFolderTrust(skip) {
      await live().request("core.set_folder_trust", {
        skip_folder_trust: skip,
      });
    },
    newRolesPermission: () => store.core()?.new_roles_permission,
    async setNewRolesPermission(value) {
      await live().request("settings.set", {
        id: "new_roles_permission",
        value,
      });
    },
    async rolesToChange(permission) {
      const { roles } = await live().request("role.list", {});
      return roles.filter(
        (role) => (role.profile?.permission ?? "default") !== permission,
      ).length;
    },
    applyNewRolesPermission: (permission) =>
      ask("role.apply_permission_default", { permission }),
    buildCheck() {
      const build = desktop();
      if (build === null || connection().state !== "live") return null;
      const core = coreBuild();
      return core === build.own
        ? null
        : { own: build.own, core, remedy: buildRemedy(build) };
    },
    restart,
    shutdownReady,
    async requestRestart() {
      setRestart({ step: "counting" });
      try {
        // Fresh at click time: the sibling may have changed, and the core may
        // have started terminals the window has not heard of yet.
        const [build, listed] = await Promise.all([
          readDesktop(),
          live().request("terminal.list", {}),
        ]);
        if (build === null || buildRemedy(build) !== "restart") {
          setRestart({ step: "idle" });
          return;
        }
        const running = listed.terminals.filter(
          (terminal) =>
            terminal.state === "running" || terminal.state === "starting",
        ).length;
        setRestart({ step: "confirm", running });
      } catch (error) {
        setRestart({ step: "failed", error });
      }
    },
    async confirmRestart() {
      const own = desktop()?.own;
      if (!options.restartCore || !own) {
        setRestart({
          step: "failed",
          error: new CoreNotReady("disconnected"),
        });
        return;
      }
      setRestart({ step: "restarting" });
      let settle: (failure: Error | null) => void = () => undefined;
      const outcome = new Promise<Error | null>((resolve) => {
        settle = resolve;
      });
      const waiting: NonNullable<typeof replacement> = {
        own,
        settle,
        answered: false,
      };
      replacement = waiting;
      try {
        await options.restartCore((status) => {
          if (replacement === waiting) setShutdownReady(status);
        });
        setShutdownReady(null);
        // The old connection ends with the old core; connect to the new one at once.
        wake.resolve();
        if (!waiting.answered)
          waiting.timer = setTimeout(
            () => settle(new RestartIncomplete("timeout", null)),
            options.restartBoundMs ?? RESTART_BOUND_MS,
          );
        const failure = await outcome;
        setRestart(
          failure ? { step: "failed", error: failure } : { step: "idle" },
        );
      } catch (error) {
        setRestart({ step: "failed", error });
      } finally {
        clearTimeout(waiting.timer);
        replacement = undefined;
        setShutdownReady(null);
      }
    },
    cancelRestart() {
      setRestart({ step: "idle" });
    },
    dismissRestart() {
      setRestart({ step: "idle" });
      wake.resolve();
    },
    async listRepositories() {
      const folder = projectsRoot();
      if (!folder)
        throw new Error("The core has not named the projects folder");
      return options.listRepositories(folder);
    },
    async registerProject(path, track, as) {
      const result = await perform("project.register", { path, ...as }, track);
      if (result.outcome === "registered" && !result.project.sandbox)
        offerMemory(result.project.id);
      return toProject(result.project);
    },
    async removeProject(projectId, track) {
      await perform("project.remove", { project_id: projectId }, track);
    },
    async setTerminalHistory(projectId, lines) {
      await live().request("settings.set", {
        id: "terminal_history_lines",
        project_id: projectId,
        value: lines,
      });
    },
    sandboxAvailable() {
      return !!shown()?.welcome.features.includes("sandbox");
    },
    async createSandbox(track) {
      const result = await perform("project.create_sandbox", {}, track);
      return toProject(result.project);
    },
    async removeSandbox(project, track) {
      await perform(
        "project.remove_sandbox",
        { project_id: project.id, confirm_path: project.path },
        track,
      );
    },
    async createWorktree(input, track) {
      await perform(
        "worktree.create",
        {
          project_id: input.projectId,
          task: input.task,
          branch: { name: input.branch, mode: "new" },
          base: { ref: input.base },
        },
        track,
      );
    },
    async removeWorktree(input, track) {
      const { branch } = await perform(
        "worktree.remove",
        {
          worktree_id: input.worktreeId,
          confirm_external: input.confirmExternal || undefined,
          delete_branch: input.deleteBranch,
          ignored_digest: input.ignoredDigest,
        },
        track,
      );
      return branch;
    },
    async cleanWorktree({ worktreeId, branch, head }, track) {
      await perform(
        "worktree.remove",
        { worktree_id: worktreeId, cleanup: { branch, head } },
        track,
      );
    },
    async reconcileWorktrees(projectId) {
      const { worktrees } = await live().request("worktree.list", {
        project_id: projectId,
      });
      return worktrees;
    },
    worktrees: (projectId) =>
      snapshotKnown()
        ? timed("lists", () =>
            probe.repair
              ? worktreesOf(projectId)
              : projectWorktrees(store.worktrees(), projectId),
          )
        : null,
    terminalClient: shown,
    cleanupPass: (projectId) => store.cleanupPasses().get(projectId),
    dialogueUpdates: store.dialogueUpdates,
    dialogueResync: store.dialogueResync,
    dialogueSnapshots: store.dialogueSnapshots,
    terminal: (id) => terminalViews().find((terminal) => terminal.id === id),
    rereadTerminal: store.rereadTerminal,
    terminals: (projectId) =>
      terminalViews()
        .filter((terminal) => terminal.project_id === projectId)
        .sort((a, b) => a.position - b.position),
    async createTerminal(input, track) {
      const { terminal } = await perform("terminal.create", input, track);
      return terminal;
    },
    async respawnTerminal(terminal, track) {
      await perform(
        "terminal.respawn",
        { terminal_id: terminal.id, expect_generation: terminal.generation },
        track,
      );
    },
    async closeTerminal(terminal, track) {
      await perform(
        "terminal.close",
        { terminal_id: terminal.id, expect_generation: terminal.generation },
        track,
      );
    },
    phase(opId) {
      return (
        store.operations().find((operation) => operation.op_id === opId)
          ?.phase ?? null
      );
    },
    accounts() {
      const connected = shown();
      return connected && offersAccounts(connected) ? accounts : null;
    },
    creation: () =>
      shown()?.welcome.features.includes(CREATE_FEATURE) ? creation : null,
    roleControl,
    async listRoles(projectId, options) {
      const { roles } = await live().request(
        "role.list",
        {
          project_id: projectId,
        },
        undefined,
        options,
      );
      return roles.map((role) => ownerStandingMail(role, features()));
    },
  };

  return {
    core,
    control: controlState,
    currentClient: core.terminalClient,
    liveRoles,
    projectCi: (projectId) => ask("project.ci", { project_id: projectId }),
    projectCiUpdates: store.projectCiUpdates,
    listProjects: () => whenLive(() => projectList(store.projects())),
    listWorktrees: (projectId) =>
      whenLive(() => projectWorktrees(store.worktrees(), projectId)),
    doubt(on) {
      inDoubt = on && client !== undefined;
      holdActs();
      setDoubted(inDoubt);
    },
    elsewhere(takeOver) {
      const away = takeOver !== undefined;
      setElsewhere(() => takeOver);
      if (away === givenAway) return;
      givenAway = away;
      unconnected ||= away;
      // Back here, the values have the time of any return.
      if (client === undefined && untrack(shown)) holdValues();
    },
    waits: () => unconnected,
    refuseActs(on) {
      refusing = on;
      holdActs();
    },
    start() {
      if (started) return;
      started = true;
      void readDesktop();
      void run();
    },
    stop() {
      stopped = true;
      clearTimeout(held);
      store.disconnect();
      client?.close();
      wake.resolve();
    },
  };
}
