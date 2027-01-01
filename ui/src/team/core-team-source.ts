// The core-backed TeamSource (tasks.md 9.2, S3-T6). A project's team is its
// task journal: `task.list` for the board, `mail.list` for the questions to
// the owner, `role.list` for the names. The `tasks` topic keeps it live: each
// `task.updated` replaces a row, and a task open on screen reads its whole
// record again. With a core and no tasks the board says so; it never shows
// demo data. A core without the feature has no team here, as before S3.
//
// A read that started before a newer change of its task, or on an earlier
// connection, never replaces what the window shows now. Each task's summary
// has its own freshness, the sequence of the last `task.updated` applied, so
// mail and a stack's other tasks never stand in for a summary. The owner's
// actions go out, and the composer is enabled, only on a connection whose
// reads are done: a note typed while the core is away stays in its field and
// is sent again by the owner, to the holder the window shows then. The
// team's size follows the `roles` topic when the connection carries it.
import { shownRoleTitle } from "./role-titles";
import {
  createEffect,
  createRoot,
  createSignal,
  runWithOwner,
  untrack,
  type Accessor,
} from "solid-js";
import {
  CoreError,
  newOpId,
  prepareOperation,
  type CoreClient,
  type EventFrame,
} from "../ipc/client";
import type { Args, Mutation, Result } from "../ipc/wire";
import type {
  Common_TaskCiRequirement,
  Common_TaskMail,
  Common_TaskMailTo,
  Common_TaskMergeCheck,
  Common_TaskPolicy,
  Common_TaskSummary,
  Wire,
} from "../ipc/wire.generated";
import { CoreNotReady, type CoreSource } from "../data/core-source";
import { strings } from "../strings";
import { createPacer } from "../usage/refresh";
import { raisedToOwner } from "../waiting/raised";
import { createDemoTeamSource } from "./demo-team-source";
import {
  mergeChecksKey,
  permitsTaskAction,
  type TaskJournalActions,
} from "./task-actions";
import {
  stoppedOf,
  type HolderStop,
  type HolderWarning,
  type Stopped,
} from "./stop";
import { createTaskJournalActions } from "./task-actions-core";
import {
  answerKept,
  detailTask,
  policyOf,
  questionOf,
  summaryTask,
  withChoices,
  type TaskKeys,
} from "./task-wire";
import type {
  ClientId,
  MergePolicy,
  Party,
  Team,
  TeamChange,
  TeamLink,
  TeamSource,
} from "./team-source";

/** The protocol feature of the steps; the core offers it with the journal (strictness.md 8). */
const STRICTNESS_FEATURE = "strictness";
/** The protocol feature of the task journal (tasks.md 7.1). */
export const TASKS_FEATURE = "tasks";

export function offersTasks(client: CoreClient): boolean {
  return client.welcome.features.includes(TASKS_FEATURE);
}

/** The group of its limits that Antigravity's Claude and GPT models share, as the core names it. */
const HOSTED_MODELS = "Claude and GPT models";

/**
 * Says of each event whether the project's accounts may have models of other
 * makers since. The core sends no `strictness.updated` for that, and the event
 * comes on the window's own subscription, so whoever reads the steps looks at
 * every event for it.
 */
export function watchMakers(projectId: string) {
  /** Whether the limits of an Antigravity account named that group when last seen. */
  const hosted = new Map<string, boolean>();
  return (event: EventFrame): boolean => {
    if (!("sub" in event)) return false;
    if (event.name === "account.removed") return true;
    if (event.name === "account.project.updated")
      return event.data.settings.project_id === projectId;
    if (event.name !== "account.added" && event.name !== "account.updated")
      return false;
    const { id, client, limits } = event.data.account;
    if (client !== "antigravity") return event.name === "account.added";
    // It counts as Anthropic too only while its limits have the group
    // (strictness.md 2). An account not seen yet can have changed while there
    // was no connection.
    const had = hosted.get(id);
    const has = Boolean(
      limits?.windows.some(({ name }) => name.startsWith(HOSTED_MODELS)),
    );
    hosted.set(id, has);
    return event.name === "account.added" || has !== had;
  };
}

/** Whether the connection of `client` has ended. */
function closed(client: CoreClient): boolean {
  let ended = false;
  client.onClose(() => (ended = true))();
  return ended;
}

const noModels: Record<ClientId, string[]> = {
  claude: [],
  codex: [],
  antigravity: [],
  qwen: [],
};

/** Pages of `task.list`: 500 rows each, ten at most. */
const PAGE = 500;
const PAGES = 10;
/** A task's journal and thread as read for its view. */
const EVENTS = 500;
const MAIL = 200;
/**
 * How many of a thread's newest messages are read to reach one opened from
 * a search: the search reads the newest 5,000 messages
 * (docs/contracts/search.md), so the one it found is among them. Counted in
 * messages, as `mail.list` gives fewer a page than asked (review B6).
 */
const MAIL_REACH = 5_000;
/** Changes of one task within this time read its record once. */
const SETTLE_MS = 250;
/** Open work and review read for their holder's stop after a new connection. */
const ENDED_READS = 40;

type Apply = (change: TeamChange) => void;

/** A stop of a holder that the core recorded at `iso`. */
function stoppedAt(iso: string, why: HolderStop | null): Stopped {
  return { at: strings.team.at(iso), why };
}

/** Work or a review whose holder does nothing now. */
function standsStill(summary: Common_TaskSummary): boolean {
  const purpose = summary.holder?.purpose;
  return (
    summary.state === "open" &&
    summary.status !== "working" &&
    (purpose === "work" || purpose === "review")
  );
}

/** A party on screen as a mail address. */
function addressOf(party: Party): Common_TaskMailTo {
  return party.startsWith("cli:")
    ? { kind: "cli", session: party.slice(4) }
    : { kind: "role", role_id: party };
}

/** The policy's required jobs; null when every job counts (tasks.md 5.6). */
function requiredOf(
  policy: Common_TaskPolicy,
): readonly Common_TaskCiRequirement[] | null {
  if (policy.ci.mode === "required") return policy.ci.required;
  return policy.ci.mode === "none" ? [] : null;
}

/** The stack below a task and the task itself, in merge order (tasks.md 5.4). */
function stackOf(
  summary: Common_TaskSummary,
  byId: ReadonlyMap<string, Common_TaskSummary>,
): string[] {
  const chain = [summary.id];
  let below = summary.stacked_on ? byId.get(summary.stacked_on) : undefined;
  while (below && below.state === "open" && chain.length < 10) {
    if (chain.includes(below.id)) break;
    chain.unshift(below.id);
    below = below.stacked_on ? byId.get(below.stacked_on) : undefined;
  }
  return chain;
}

interface Feed {
  projectId: string;
  /** The core's summaries by id, and the ids by key. */
  byId: Map<string, Common_TaskSummary>;
  byKey: Map<string, string>;
  /** Tasks open on screen: their whole record stays fresh. */
  opened: Set<string>;
  /** A message a task's thread reaches back to, by task id (ADE-281). */
  reach: Map<string, { message: string; didRead?: (found: boolean) => void }>;
  watchers: Set<Apply>;
  team: Promise<Team | null> | null;
  reads: Map<string, ReturnType<typeof createPacer>>;
  stop: (() => void) | null;
  /**
   * When and why the holder stopped without returning the task (tasks.md
   * 2.4), by task id; null once something happened after it.
   */
  ended: Map<string, Stopped | null>;
  /** What looks wrong about a holder that runs, the same way. */
  warned: Map<string, HolderWarning | null>;
  /** The tasks of the questions that went up to the owner (tasks.md 3.6). */
  raised: ReadonlySet<string>;
  /** The owner's open questions as last read; `turn` tells which read is the newer one. */
  open: { turn: number; mail: readonly Common_TaskMail[]; failed: boolean };
  questionTurns: number;
  /** The questions as the core gave them, for an answer being written. */
  questions: Map<string, Common_TaskMail>;
  /** Role ids whose names the window has read, and their names. */
  named: Set<string>;
  names: Record<Party, string>;
  /**
   * Per task id, the sequence of the last `task.updated` whose summary was
   * applied: a summary read before it is older and is dropped.
   */
  summaries: Map<string, number>;
  planningWrites: Map<string, string>;
  /**
   * Changes of what an open task's record shows, per task id: its summary,
   * its mail, the tasks below it in its stack. A record read before one of
   * them is dropped, and each of them reads the record again.
   */
  changes: Map<string, number>;
  /** Connections followed: a read from an earlier one is dropped. */
  epoch: number;
  /** The connection whose reads are done; the owner's actions wait for it. */
  synced: number;
  /** The policy's required jobs for «Проверки»; null when every job counts. */
  required: readonly Common_TaskCiRequirement[] | null;
  actionRevision: [
    Accessor<number>,
    (update: (value: number) => number) => void,
  ];
  /** Rises when a step has changed, or may have while nobody followed. */
  policyRevision: [
    Accessor<number>,
    (update: (value: number) => number) => void,
  ];
  /** Rises when a notice of a changed step was stored, read or closed, and when `watchMakers` says so. */
  toldRevision: [Accessor<number>, (update: (value: number) => number) => void];
  /** `watchAccounts` listens for this project. */
  accounts: boolean;
  /** The tasks that pages show now, by key, and how many pages show each. */
  shown: Map<string, number>;
  /**
   * Opened tasks that no page showed when a step they count by may have
   * changed: each is read when a page shows it again.
   */
  stale: Set<string>;
  mergeObservations: Map<string, { key: string | null; revision: number }>;
  taskActions: TaskJournalActions;
}

/** When a read started: its connection, and its task's changes or summary. */
interface Ticket {
  epoch: number;
  changes: number;
}

export function createCoreTeamSource(core: CoreSource): TeamSource {
  const feeds = new Map<string, Feed>();
  const roleOptions = createDemoTeamSource();

  /** The live connection, once there is one. */
  function liveClient(): Promise<CoreClient> {
    const now = untrack(core.currentClient);
    if (now) return Promise.resolve(now);
    return new Promise((resolve) => {
      createRoot((dispose) => {
        createEffect(core.currentClient, (client) => {
          if (!client) return;
          queueMicrotask(dispose);
          resolve(client);
        });
      });
    });
  }

  /** The first connection other than `old` that offers tasks. */
  function clientAfter(old: CoreClient | undefined): Promise<CoreClient> {
    return new Promise((resolve) => {
      createRoot((dispose) => {
        createEffect(core.currentClient, (client) => {
          if (!client || client === old || !offersTasks(client)) return;
          queueMicrotask(dispose);
          resolve(client);
        });
      });
    });
  }

  function feedOf(projectId: string): Feed {
    let feed = feeds.get(projectId);
    if (!feed) {
      const entry: Feed = {
        projectId,
        byId: new Map(),
        byKey: new Map(),
        opened: new Set(),
        reach: new Map(),
        watchers: new Set(),
        team: null,
        reads: new Map(),
        stop: null,
        ended: new Map(),
        warned: new Map(),
        raised: new Set(),
        open: { turn: 0, mail: [], failed: false },
        questionTurns: 0,
        questions: new Map(),
        named: new Set(),
        names: {},
        summaries: new Map(),
        planningWrites: new Map(),
        changes: new Map(),
        epoch: 0,
        synced: -1,
        required: null,
        actionRevision: createSignal(0),
        policyRevision: createSignal(0),
        toldRevision: createSignal(0),
        accounts: false,
        shown: new Map(),
        stale: new Set(),
        mergeObservations: new Map(),
        taskActions: createTaskJournalActions({
          projectId,
          client: core.currentClient,
          ready: () => {
            entry.actionRevision[0]();
            return ready(entry);
          },
          version: (id, merge) => {
            entry.actionRevision[0]();
            const ids = merge ? [id, ...below(entry, id)] : [id];
            return JSON.stringify([
              entry.epoch,
              ids.map((member) => {
                const row = entry.byId.get(member);
                return [
                  member,
                  entry.summaries.get(member),
                  row?.holder,
                  row?.state,
                  row?.head,
                  row?.stacked_on,
                  row?.updated_at,
                ];
              }),
              merge
                ? [
                    entry.mergeObservations.get(id)?.revision,
                    core.projectCiUpdates().get(projectId),
                  ]
                : liveRoles(entry)?.map(
                    ({ id, terminal_id, state, worktree_id, control }) => [
                      id,
                      terminal_id,
                      state,
                      worktree_id,
                      control?.set,
                    ],
                  ),
            ]);
          },
          summaries: () => entry.byId.values(),
          refresh: (id) => {
            if (entry.opened.has(id)) refreshDetail(entry, id);
          },
        }),
      };
      feed = entry;
      feeds.set(projectId, feed);
    }
    return feed;
  }

  const keysOf = (feed: Feed): TaskKeys => ({
    key: (id) => (id ? (feed.byId.get(id)?.key ?? null) : null),
  });

  const emit = (feed: Feed, change: TeamChange) => {
    for (const apply of feed.watchers) apply(change);
  };

  const changed = (feed: Feed, id: string) =>
    feed.changes.set(id, (feed.changes.get(id) ?? 0) + 1);
  const ticket = (feed: Feed, id: string): Ticket => ({
    epoch: feed.epoch,
    changes: feed.changes.get(id) ?? 0,
  });
  /** Nothing newer than the read came for its task's record since it started. */
  const current = (feed: Feed, id: string, start: Ticket) =>
    start.epoch === feed.epoch && start.changes === (feed.changes.get(id) ?? 0);
  const summaryTicket = (feed: Feed, id: string): Ticket => ({
    epoch: feed.epoch,
    changes: feed.summaries.get(id) ?? -1,
  });
  /** No newer summary of the task came since the read started. */
  const freshSummary = (feed: Feed, id: string, start: Ticket) =>
    start.epoch === feed.epoch &&
    start.changes === (feed.summaries.get(id) ?? -1);

  /** The roles the `roles` topic keeps for the project, if it is followed. */
  const liveRoles = (feed: Feed) => core.liveRoles?.(feed.projectId) ?? null;

  /** Ready for the owner's actions: this connection's reads are done. */
  const ready = (feed: Feed) => feed.synced === feed.epoch;

  /**
   * A new connection, lost events, or nobody following: what was read goes
   * stale, event sequences start over, and the owner's actions wait.
   */
  function restart(feed: Feed) {
    feed.epoch += 1;
    for (const read of feed.reads.values()) read.stop();
    feed.reads.clear();
    feed.summaries.clear();
    feed.mergeObservations.clear();
    // The next connection reads every opened task again.
    feed.stale.clear();
    feed.actionRevision[1]((revision) => revision + 1);
    emit(feed, { kind: "ready", ready: false });
  }

  function refreshRead(
    feed: Feed,
    key: string,
    minMs: number,
    read: (client: CoreClient, epoch: number) => Promise<void>,
  ) {
    let pacer = feed.reads.get(key);
    if (!pacer) {
      pacer = createPacer(minMs, async () => {
        const client = untrack(core.currentClient);
        if (client && offersTasks(client)) await read(client, feed.epoch);
      });
      feed.reads.set(key, pacer);
    }
    return pacer.poke();
  }

  /** The tasks below one in its stack, open or not, nearest first. */
  function below(feed: Feed, id: string): string[] {
    const found: string[] = [];
    let next = feed.byId.get(id)?.stacked_on ?? null;
    while (next && found.length < 10 && !found.includes(next)) {
      found.push(next);
      next = feed.byId.get(next)?.stacked_on ?? null;
    }
    return found;
  }

  /** A board row, with what the window knows of the holder's stop. */
  function row(feed: Feed, summary: Common_TaskSummary) {
    const task = summaryTask(summary, keysOf(feed));
    if (feed.ended.has(summary.id)) {
      const stopped = feed.ended.get(summary.id);
      task.holderEnded = stopped?.at ?? null;
      task.holderStop = stopped?.why ?? null;
    }
    if (feed.warned.has(summary.id))
      task.holderWarning = feed.warned.get(summary.id) ?? null;
    return task;
  }

  /**
   * Whether the holder of a task stopped without returning it (tasks.md 2.4),
   * read from its record; the row follows when that changed.
   */
  async function readMarker(client: CoreClient, feed: Feed, id: string) {
    let start = summaryTicket(feed, id);
    let { task } = await client.request(
      "task.get",
      { task: { task_id: id } },
      undefined,
      { background: true },
    );
    // A newer summary came while it was read: its record is read again, so
    // the stop is never left as the older read had it.
    for (let tries = 0; !freshSummary(feed, id, start) && tries < 2; tries++) {
      if (start.epoch !== feed.epoch) return;
      start = summaryTicket(feed, id);
      ({ task } = await client.request(
        "task.get",
        { task: { task_id: id } },
        undefined,
        { background: true },
      ));
    }
    if (!freshSummary(feed, id, start)) return;
    remember(feed, task);
    const open = task.assignments.find(
      (item) => item.id === task.holder?.assignment_id,
    );
    const stopped = open?.worker_ended
      ? stoppedAt(open.worker_ended.at, open.worker_ended)
      : null;
    const warning = open?.worker_warning ?? null;
    // The reset, and whether the agent goes on, can change on one stop.
    const known = [feed.ended.get(id) ?? null, feed.warned.get(id) ?? null];
    if (JSON.stringify([stopped, warning]) === JSON.stringify(known)) return;
    feed.ended.set(id, stopped);
    feed.warned.set(id, warning);
    emit(feed, { kind: "task", task: row(feed, task) });
  }

  /**
   * The summary has no `worker_ended`: the open work and review of the
   * project are read once, the newest first, for the roster and the board.
   */
  function refreshMarker(feed: Feed, id: string) {
    return refreshRead(feed, `marker:${id}`, 0, (client) =>
      readMarker(client, feed, id),
    );
  }

  async function readEnded(feed: Feed) {
    const epoch = feed.epoch;
    const working = [...feed.byId.values()]
      .filter(
        (summary) =>
          summary.state === "open" &&
          (summary.holder?.purpose === "work" ||
            summary.holder?.purpose === "review"),
      )
      .sort((a, b) => b.updated_at.localeCompare(a.updated_at))
      .slice(0, ENDED_READS);
    for (const summary of working) {
      if (epoch !== feed.epoch) return;
      await refreshMarker(feed, summary.id);
    }
  }

  function remember(feed: Feed, summary: Common_TaskSummary) {
    feed.byId.set(summary.id, summary);
    feed.byKey.set(summary.key, summary.id);
  }

  async function readTasks(client: CoreClient, feed: Feed) {
    const tasks: Common_TaskSummary[] = [];
    let before: string | undefined;
    for (let page = 0; page < PAGES; page++) {
      const result = await client.request(
        "task.list",
        {
          project_id: feed.projectId,
          state: "all",
          limit: PAGE,
          ...(before ? { before } : {}),
        },
        undefined,
        { background: true },
      );
      tasks.push(...result.tasks);
      if (!result.next) break;
      before = result.next;
    }
    return tasks;
  }

  /** The policy's required jobs, kept for «Проверки». */
  async function readRequired(client: CoreClient, feed: Feed) {
    try {
      const { policy } = await client.request(
        "task.policy.get",
        {
          project_id: feed.projectId,
        },
        undefined,
        { background: true },
      );
      return requiredOf(policy);
    } catch {
      return feed.required;
    }
  }

  /**
   * The owner's unanswered questions, as the core keeps them. Of two reads the one asked for later
   * counts, whichever is answered first.
   */
  async function readQuestionMail(
    client: CoreClient,
    feed: Feed,
  ): Promise<void> {
    const epoch = feed.epoch;
    const turn = ++feed.questionTurns;
    const current = () => epoch === feed.epoch && turn >= feed.open.turn;
    const questions: Common_TaskMail[] = [];
    try {
      let before: string | null = null;
      do {
        const page: Result<"mail.list"> = await client.request(
          "mail.list",
          {
            project_id: feed.projectId,
            to_owner: true,
            unanswered: true,
            limit: MAIL,
            ...(before ? { before } : {}),
          },
          undefined,
          { background: true },
        );
        questions.push(
          ...page.messages.filter((mail) => mail.kind === "question"),
        );
        before = page.next;
      } while (before && current());
    } catch {
      if (current()) feed.open = { ...feed.open, turn, failed: true };
      return;
    }
    if (!current()) return;
    feed.open = { turn, mail: questions, failed: false };
    for (const mail of questions) feed.questions.set(mail.id, mail);
    feed.raised = new Set(
      questions
        .filter(raisedToOwner)
        .flatMap(({ task_id }) => (task_id ? [task_id] : [])),
    );
  }

  /**
   * The questions with their tasks' keys: mapped only once the summaries
   * that name those tasks are in the window.
   */
  const questionsOf = (feed: Feed, mail: readonly Common_TaskMail[]) => {
    const keys = keysOf(feed);
    return mail.map((item) => questionOf(item, keys));
  };

  const publishQuestions = (feed: Feed) =>
    emit(
      feed,
      feed.open.failed
        ? { kind: "questionsFailed" }
        : { kind: "questions", questions: questionsOf(feed, feed.open.mail) },
    );

  /** The roles' names, removed ones too, and how many roles are not removed. */
  async function readNames(
    client: CoreClient,
    feed: Feed,
  ): Promise<{
    names: Record<Party, string>;
    roles?: number;
    boardRoles?: readonly string[];
  }> {
    const epoch = feed.epoch;
    try {
      const { roles } = await client.request(
        "role.list",
        {
          project_id: feed.projectId,
          include_removed: true,
        },
        undefined,
        { background: true },
      );
      if (epoch !== feed.epoch) return { names: { ...feed.names } };
      for (const role of roles) {
        feed.names[role.id] = shownRoleTitle(role);
        feed.named.add(role.id);
      }
      // The topic's roles are newer than a list read before its last event.
      const live = untrack(() => liveRoles(feed));
      const active = live ?? roles.filter((role) => role.removed_at === null);
      return {
        names: { ...feed.names },
        roles: active.length,
        boardRoles: active.map((role) => role.id),
      };
    } catch {
      // Without the roles a holder shows as an unknown agent.
      const live = untrack(() => liveRoles(feed));
      return {
        names: { ...feed.names },
        ...(live
          ? { roles: live.length, boardRoles: live.map((role) => role.id) }
          : {}),
      };
    }
  }

  /**
   * The whole record of an opened task, with its journal, mail and check;
   * null when something newer came while it was read.
   */
  async function readDetail(client: CoreClient, feed: Feed, id: string) {
    const start = ticket(feed, id);
    const { task: detail } = await client.request(
      "task.get",
      {
        task: { task_id: id },
      },
      undefined,
      { background: true },
    );
    const [journal, mail, check] = await Promise.all([
      client
        .request("task.events", { task_id: id, limit: EVENTS }, undefined, {
          background: true,
        })
        .catch(() => undefined),
      readThread(client, feed.projectId, id, feed.reach.get(id)?.message).then(
        (mail) => {
          for (const item of mail)
            if (item.kind === "question") feed.questions.set(item.id, item);
          return mail;
        },
        (): Common_TaskMail[] => [],
      ),
      detail.state === "open" && (detail.head || detail.report_id)
        ? client
            .request(
              "merge.check",
              {
                project_id: feed.projectId,
                task_ids: stackOf(detail, feed.byId),
              },
              undefined,
              { background: true },
            )
            .then((result): Common_TaskMergeCheck | null => result.check)
            .catch(() => null)
        : Promise.resolve(null),
    ]);
    if (!current(feed, id, start)) return null;
    remember(feed, detail);
    const observation = check ? mergeChecksKey(check) : null;
    const previous = feed.mergeObservations.get(id);
    if (!previous || previous.key !== observation) {
      feed.mergeObservations.set(id, {
        key: observation,
        revision: (previous?.revision ?? 0) + 1,
      });
      feed.actionRevision[1]((revision) => revision + 1);
    }
    const task = detailTask(
      detail,
      {
        events: journal?.events ?? [],
        olderActivity: journal?.next,
        mail,
        check,
        required: feed.required,
      },
      keysOf(feed),
    );
    if (!journal) task.activity = undefined;
    feed.ended.set(id, stoppedOf(task));
    feed.warned.set(id, task.holderWarning ?? null);
    return task;
  }

  /**
   * A task's newest messages; with `reach`, older pages too until that
   * message is in, or the search's 5,000 are. Ids grow with time, so a page
   * that ends below it has it.
   */
  async function readThread(
    client: CoreClient,
    projectId: string,
    taskId: string,
    reach: string | undefined,
  ): Promise<Common_TaskMail[]> {
    const mail: Common_TaskMail[] = [];
    let before: string | null | undefined;
    for (;;) {
      const result = await client.request(
        "mail.list",
        {
          project_id: projectId,
          task_id: taskId,
          limit: MAIL,
          ...(before ? { before } : {}),
        },
        undefined,
        { background: true },
      );
      mail.push(...result.messages);
      before = result.next;
      if (!reach || !before || before <= reach) break;
      if (result.messages.length === 0 || mail.length >= MAIL_REACH) break;
    }
    return mail;
  }

  function refreshDetail(feed: Feed, id: string) {
    void refreshRead(feed, `detail:${id}`, SETTLE_MS, async (client, epoch) => {
      if (!feed.opened.has(id)) return;
      // This read starts after whatever made the task old.
      feed.stale.delete(id);
      const reach = feed.reach.get(id);
      const finished = (found: boolean) => {
        if (!reach || feed.reach.get(id) !== reach || feed.epoch !== epoch)
          return;
        const didRead = reach.didRead;
        reach.didRead = undefined;
        didRead?.(found);
      };
      try {
        const task = await readDetail(client, feed, id);
        if (!task) return;
        emit(feed, { kind: "task", task });
        if (reach?.didRead)
          finished(
            task.messages.some((message) => message.id === reach.message),
          );
      } catch {
        if (!closed(client)) finished(false);
      }
    });
  }

  /** Everything again: after a new connection or a lost event. */
  async function resync(client: CoreClient, feed: Feed) {
    const epoch = feed.epoch;
    const seen = new Map(feed.summaries);
    const [tasks, names, required] = await Promise.all([
      readTasks(client, feed),
      readNames(client, feed),
      readRequired(client, feed),
      readQuestionMail(client, feed),
    ]);
    if (epoch !== feed.epoch) return;
    feed.required = required;
    emit(feed, { kind: "names", ...names });
    const fresh = tasks.filter(
      (summary) => feed.summaries.get(summary.id) === seen.get(summary.id),
    );
    for (const summary of fresh) remember(feed, summary);
    for (const summary of fresh) {
      // Only a newer summary of this task stands in for its row: one that a
      // `task.updated` brought while the list was read, already applied on
      // this connection. Mail and other tasks' changes never do.
      emit(feed, { kind: "task", task: row(feed, summary) });
    }
    // The keys of the tasks just listed are known now, those created while
    // the window was away included. A message may have had the questions read
    // again meanwhile.
    publishQuestions(feed);
    // A step can have changed while the connection was away.
    if (feed.synced >= 0) feed.policyRevision[1]((revision) => revision + 1);
    // Every row is this connection's: the owner may act and write again.
    feed.synced = epoch;
    feed.actionRevision[1]((revision) => revision + 1);
    emit(feed, { kind: "ready", ready: true });
    for (const id of feed.opened) refreshDetail(feed, id);
    await readEnded(feed);
  }

  /**
   * A step changed somewhere in the project, and `task.updated` comes only
   * for a task whose own step it was (tasks.md 7.4). An open task without a
   * step of its own counts by another's; one with its own Draft or Fast
   * still takes the checks of the branch it goes to, and its merge check
   * covers the stack below it. So what was asked of any open task before is
   * old. One that a page shows is read again with its merge conditions. One
   * that is only kept is not, since a merge check can cost a dozen calls to
   * GitHub: it is read when a page shows it again. The task whose own step
   * changed, and the open tasks above it, are read here as well and not at its
   * `task.updated`: the core sends this event after every journal row that
   * names the step alone, and an idle pacer would start a read at each of
   * the two.
   */
  function stepsChanged(feed: Feed) {
    for (const id of feed.opened) {
      const held = feed.byId.get(id);
      if (!held || held.state !== "open") continue;
      changed(feed, id);
      if (feed.shown.has(held.key)) refreshDetail(feed, id);
      else feed.stale.add(id);
    }
  }

  const refreshQuestions = (feed: Feed) =>
    refreshRead(feed, "questions", 0, async (client, epoch) => {
      await readQuestionMail(client, feed);
      if (feed.epoch === epoch) publishQuestions(feed);
    });

  function onEvent(feed: Feed, event: Wire["subscriptionEvent"]) {
    if (event.name === "task.updated") {
      const summary = event.data.task;
      if (summary.project_id !== feed.projectId) return;
      feed.summaries.set(summary.id, event.ev);
      changed(feed, summary.id);
      const previousAssignment = feed.byId.get(summary.id)?.holder
        ?.assignment_id;
      const assignment = summary.holder?.assignment_id;
      remember(feed, summary);
      feed.actionRevision[1]((revision) => revision + 1);
      const journal = event.data.event;
      // The marker belongs to the current assignment and its generation.
      const currentAssignment =
        assignment !== undefined && assignment === journal?.data.assignment_id;
      if (journal?.kind === "worker_ended" && currentAssignment)
        feed.ended.set(
          summary.id,
          stoppedAt(journal.at, journal.data.worker_ended ?? null),
        );
      else if (journal?.kind === "worker_warned" && currentAssignment) {
        // Of several that stand the core shows the first (tasks.md 2.4).
        if (feed.warned.get(summary.id)) void refreshMarker(feed, summary.id);
        else feed.warned.set(summary.id, journal.data.worker_warning ?? null);
      } else if (
        previousAssignment !== assignment ||
        (journal?.kind === "session_changed" && currentAssignment)
      ) {
        feed.ended.set(summary.id, null);
        feed.warned.set(summary.id, null);
      } else if (
        !journal &&
        (feed.ended.get(summary.id) ||
          feed.warned.get(summary.id) ||
          standsStill(summary))
      )
        // The core clears the stop or a warning without a journal row when
        // the holder goes on, and writes a stop again when a recovery has
        // failed (tasks.md 2.4): a change of status alone reads it again.
        void refreshMarker(feed, summary.id);
      emit(feed, { kind: "task", task: row(feed, summary) });
      // The end of the work closes a question that went up, and no message
      // says so.
      if (feed.raised.has(summary.id)) void refreshQuestions(feed);
      // A row of the task's own step and nothing else: `strictness.updated`
      // follows from the same change, and `stepsChanged` reads the open
      // tasks once, this one and the ones above it among them. A task that
      // is not open is none of its, and is read here.
      const fields = journal?.kind === "updated" ? journal.data.fields : null;
      const stepAlone = fields?.length === 1 && fields[0] === "strictness";
      const readLater = (id: string) =>
        stepAlone && feed.byId.get(id)?.state === "open";
      if (feed.opened.has(summary.id) && !readLater(summary.id))
        refreshDetail(feed, summary.id);
      // An open task whose stack holds this one shows its merge conditions:
      // it reads them again (tasks.md 5.4).
      for (const id of feed.opened)
        if (
          id !== summary.id &&
          below(feed, id).includes(summary.id) &&
          !readLater(id)
        ) {
          changed(feed, id);
          refreshDetail(feed, id);
        }
      // A holder started after the board loaded is new to the window.
      const holder = summary.holder?.holder;
      if (holder?.kind === "role" && !feed.named.has(holder.role_id))
        void refreshRead(feed, "role-names", 0, async (client, epoch) => {
          const names = await readNames(client, feed);
          if (feed.epoch === epoch) emit(feed, { kind: "names", ...names });
        });
    } else if (
      event.name === "sprint.changed" ||
      event.name === "sprint.membership_changed"
    ) {
      if (event.data.project_id === feed.projectId)
        emit(feed, { kind: "sprintsChanged" });
    } else if (event.name === "strictness.updated") {
      if (event.data.project_id === feed.projectId) {
        feed.policyRevision[1]((revision) => revision + 1);
        stepsChanged(feed);
      }
    } else if (event.name === "mail.updated") {
      const mail = event.data.message;
      if (mail.project_id !== feed.projectId) return;
      if (mail.notice?.event === "strictness_changed")
        feed.toldRevision[1]((revision) => revision + 1);
      if (mail.task_id) changed(feed, mail.task_id);
      if (mail.task_id && feed.opened.has(mail.task_id))
        refreshDetail(feed, mail.task_id);
      // Delivery and other mail change the thread, never the task's row.
      if (
        mail.to.kind === "owner" ||
        mail.from.kind === "owner" ||
        (mail.kind === "question" && raisedToOwner(mail))
      )
        void refreshQuestions(feed);
    }
  }

  /**
   * One listener for a project on each live connection: an account event that
   * may change the project's makers moves the revision of its steps, whether
   * its tasks are followed or not. It starts when the steps are first read or
   * the tasks first followed and stays for the life of the window, so a project
   * that is read and followed counts one event once.
   */
  function watchAccounts(feed: Feed) {
    if (feed.accounts) return;
    feed.accounts = true;
    // In a root of its own: the reader that asked first may go, and the
    // others still hear.
    runWithOwner(null, () =>
      createRoot(() => {
        createEffect(core.currentClient, (client) => {
          if (!client) return;
          const changesMakers = watchMakers(feed.projectId);
          return client.onEvent((event) => {
            if (changesMakers(event))
              feed.toldRevision[1]((revision) => revision + 1);
          });
        });
      }),
    );
  }

  /** Follows the project's `tasks` topic on each live connection. */
  function follow(feed: Feed) {
    watchAccounts(feed);
    return createRoot((dispose) => {
      createEffect(core.currentClient, (client) => {
        // Reads of the earlier connection go stale, and the owner's actions
        // wait until this one's reads are done.
        restart(feed);
        if (!client || !offersTasks(client)) return;
        let sub: number | undefined;
        let active = true;
        const leave = (id: number) =>
          void client
            .request("events.unsubscribe", { sub: id })
            .catch(() => undefined);
        const open = () =>
          client
            .request("events.subscribe", {
              topics: ["tasks"],
              project_id: feed.projectId,
            })
            .then((result) => {
              if (!active) {
                leave(result.sub);
                return;
              }
              sub = result.sub;
              // The topic has no snapshot (tasks.md 7.4): read after subscribing.
              return resync(client, feed);
            })
            .catch(() => undefined);
        const unlisten = client.onEvent((event) => {
          if (!("sub" in event) || sub === undefined || event.sub !== sub)
            return;
          if (event.name === "events.lagged") {
            // Lost events: what is in flight and on screen is read again.
            restart(feed);
            sub = undefined;
            void open();
          } else if ("ev" in event) onEvent(feed, event);
        });
        void open();
        return () => {
          active = false;
          unlisten();
          if (sub !== undefined) leave(sub);
        };
      });
      // The team's size and names as the `roles` topic keeps them: a role
      // added or removed on «Агенты» shows on «Обзор» at once.
      createEffect(
        () => liveRoles(feed),
        (roles) => {
          if (!roles) return;
          for (const role of roles) {
            feed.names[role.id] = shownRoleTitle(role);
            feed.named.add(role.id);
          }
          emit(feed, {
            kind: "names",
            names: { ...feed.names },
            roles: roles.length,
            boardRoles: roles.map((role) => role.id),
          });
        },
      );
      return dispose;
    });
  }

  async function loadTeam(feed: Feed): Promise<Team | null> {
    const client = await liveClient();
    if (!offersTasks(client)) return null;
    const [tasks, names] = await Promise.all([
      readTasks(client, feed),
      readNames(client, feed),
    ]);
    for (const summary of tasks) remember(feed, summary);
    await readQuestionMail(client, feed);
    const keys = keysOf(feed);
    return {
      agents: [],
      tasks: tasks.map((summary) => summaryTask(summary, keys)),
      models: noModels,
      accounts: [],
      questions: questionsOf(feed, feed.open.mail),
      questionsFailed: feed.open.failed,
      names: names.names,
      boardRoles: names.boardRoles,
      ...(names.roles === undefined ? {} : { roles: names.roles }),
      live: true,
      ready: ready(feed),
      taskActions: feed.taskActions,
    };
  }

  /**
   * The owner's action, on a connection whose reads are done. Without one it
   * fails at once rather than going out later to whatever the window showed
   * before: the form keeps what was typed for the owner to send again.
   */
  async function mutate<K extends Mutation>(
    feed: Feed,
    op: K,
    args: Args<K>,
  ): Promise<Result<K>> {
    return prepareOperation(op, args).attempt(planningClient(feed));
  }

  function idOf(feed: Feed, key: string): string {
    const id = feed.byKey.get(key);
    if (!id) throw new Error(`The window does not know task ${key}`);
    return id;
  }

  function planningClient(feed: Feed) {
    const client = untrack(core.currentClient);
    if (!client || !offersTasks(client) || !ready(feed))
      throw new CoreNotReady("disconnected");
    return client;
  }

  async function planningWrite<K extends Mutation>(
    feed: Feed,
    op: K,
    args: Args<K>,
  ): Promise<{ result: Result<K>; replay: boolean }> {
    const client = planningClient(feed);
    const fingerprint = JSON.stringify([op, args]);
    const pending = feed.planningWrites.get(fingerprint);
    const operation = prepareOperation(op, args, pending ?? newOpId());
    feed.planningWrites.set(fingerprint, operation.opId);
    try {
      const result = await operation.attempt(client);
      feed.planningWrites.delete(fingerprint);
      return { result, replay: pending !== undefined };
    } catch (error) {
      if (error instanceof CoreError && error.code !== "op_in_progress")
        feed.planningWrites.delete(fingerprint);
      throw error;
    }
  }

  async function boardWrite<
    K extends "task.create" | "task.update" | "task.comment" | "task.archive",
  >(feed: Feed, op: K, args: Args<K>): Promise<string> {
    const epoch = feed.epoch;
    const seen = new Map(feed.summaries);
    const {
      result: { task },
      replay,
    } = await planningWrite(feed, op, args);
    if (
      epoch === feed.epoch &&
      !replay &&
      seen.get(task.id) === feed.summaries.get(task.id)
    ) {
      changed(feed, task.id);
      remember(feed, task);
      emit(feed, { kind: "task", task: row(feed, task) });
    }
    if (feed.opened.has(task.id)) refreshDetail(feed, task.id);
    return task.key;
  }

  function link(projectId: string): TeamLink {
    const feed = feedOf(projectId);
    const project_id = projectId;
    const sprintArgs = (sprint_id: string) => ({ project_id, sprint_id });
    const sprintWrite = async <
      K extends
        "sprint.create" | "sprint.update" | "sprint.start" | "sprint.complete",
    >(
      op: K,
      args: Args<K>,
    ) => (await planningWrite(feed, op, args)).result.sprint;
    return {
      sprints: {
        async list(background = false, signal) {
          const client = planningClient(feed);
          const rows = [];
          let before: string | null = null;
          do {
            const page: Result<"sprint.list"> = await client.request(
              "sprint.list",
              {
                project_id,
                before: before ?? undefined,
              },
              undefined,
              { background, read: true, signal },
            );
            rows.push(...page.sprints);
            before = page.next_before;
          } while (before);
          return rows;
        },
        async get(id) {
          const { sprint } = await planningClient(feed).request(
            "sprint.get",
            sprintArgs(id),
          );
          return sprint;
        },
        create: (details) =>
          sprintWrite("sprint.create", { ...details, project_id }),
        update: (id, patch) =>
          sprintWrite("sprint.update", { ...sprintArgs(id), patch }),
        start: (id) => sprintWrite("sprint.start", sprintArgs(id)),
        preview: (id, destination_id) =>
          planningClient(feed).request("sprint.preview", {
            ...sprintArgs(id),
            destination_id,
          }),
        complete: ({ sprint_id, destination_id, preview_token }) =>
          sprintWrite("sprint.complete", {
            ...sprintArgs(sprint_id),
            destination_id,
            preview_token,
          }),
      },
      board: {
        mayAllowReviewRound(key) {
          const client = core.currentClient();
          const id = feed.byKey.get(key);
          return Boolean(
            client &&
            id &&
            ready(feed) &&
            permitsTaskAction(client.welcome, "task.update", projectId, [id]),
          );
        },
        create: (args) =>
          boardWrite(feed, "task.create", {
            ...args,
            project_id: projectId,
            kind: "implementation",
          }),
        async update(key, args) {
          await boardWrite(feed, "task.update", {
            ...args,
            task_id: idOf(feed, key),
          });
        },
        async comment(key, body) {
          await boardWrite(feed, "task.comment", {
            task_id: idOf(feed, key),
            body,
          });
        },
        async archive(key) {
          await boardWrite(feed, "task.archive", { task_id: idOf(feed, key) });
        },
        async history(key, before) {
          const client = untrack(core.currentClient);
          if (!client || !ready(feed)) throw new CoreNotReady("disconnected");
          return client.request("task.events", {
            task_id: idOf(feed, key),
            before_n: before,
            limit: EVENTS,
          });
        },
      },
      watch(apply) {
        feed.watchers.add(apply);
        feed.stop ??= follow(feed);
        // A session made after the reads were done learns it here.
        apply({ kind: "ready", ready: ready(feed) });
        return () => {
          feed.watchers.delete(apply);
          if (feed.watchers.size > 0) return;
          feed.stop?.();
          feed.stop = null;
          // Nothing follows the project now: what it read goes stale.
          restart(feed);
        };
      },
      async find(key, read) {
        let client = untrack(core.currentClient);
        if (client && !offersTasks(client)) return false;
        for (;;) {
          if (feed.byKey.has(key)) return true;
          client ??= await clientAfter(undefined);
          try {
            const { task } = await client.request(
              "task.get",
              {
                task: { project_id: projectId, key },
              },
              undefined,
              { read: true, ...read },
            );
            if (task.project_id !== projectId) return false;
            // A row that came while it was read is newer.
            if (!feed.byId.has(task.id)) {
              remember(feed, task);
              emit(feed, { kind: "task", task: row(feed, task) });
            }
            return true;
          } catch (error) {
            // Only the core's word makes the task missing (review B21).
            if (error instanceof CoreError) {
              if (
                error.code === "not_found" &&
                error.payload.details.kind === "task"
              )
                return false;
              throw error;
            }
            // The connection is open even if this read's deadline expired.
            if (!closed(client)) throw error;
            // The connection dropped: read it again on the next one.
            client = await clientAfter(client);
          }
        }
      },
      open(key, message, didRead) {
        const id = feed.byKey.get(key);
        if (!id) {
          didRead?.(false);
          return;
        }
        feed.opened.add(id);
        if (message) feed.reach.set(id, { message, didRead });
        refreshDetail(feed, id);
      },
      show(key) {
        feed.shown.set(key, (feed.shown.get(key) ?? 0) + 1);
        const id = feed.byKey.get(key);
        // Out of sight when a step changed: read now, unless a read that
        // started since then has it already.
        if (id && feed.stale.has(id)) refreshDetail(feed, id);
        let showing = true;
        return () => {
          if (!showing) return;
          showing = false;
          const others = (feed.shown.get(key) ?? 1) - 1;
          if (others > 0) feed.shown.set(key, others);
          else feed.shown.delete(key);
        };
      },
      async report(reportId) {
        const client = await liveClient();
        const { text } = await client.request("task.report", {
          report_id: reportId,
        });
        return text;
      },
      question: (questionId) => feed.questions.get(questionId),
      retryQuestions: () => refreshQuestions(feed),
      async answer(question, text, heldShown) {
        const taskId = question.taskId
          ? feed.byKey.get(question.taskId)
          : undefined;
        const kept = await mutate(feed, "mail.send", {
          project_id: projectId,
          to: addressOf(question.from),
          kind: "answer",
          text,
          reply_to: question.id,
          ...(taskId ? { task_id: taskId } : {}),
          ...(heldShown ? { held_shown: heldShown } : {}),
        });
        return answerKept(kept);
      },
      async write(key, text) {
        const id = idOf(feed, key);
        const holder = feed.byId.get(id)?.holder?.holder;
        if (!holder) return;
        await mutate(feed, "mail.send", {
          project_id: projectId,
          to:
            holder.kind === "role"
              ? { kind: "role", role_id: holder.role_id }
              : { kind: "cli", session: holder.session },
          kind: "note",
          text,
          task_id: id,
        });
      },
      async close(key, outcome, note, supersededBy) {
        const replaced = supersededBy
          ? feed.byKey.get(supersededBy)
          : undefined;
        await mutate(feed, "task.close", {
          task_id: idOf(feed, key),
          outcome,
          // The owner's close withdraws what is still open under the task.
          withdraw: true,
          ...(note.trim() ? { note: note.trim() } : {}),
          ...(replaced ? { superseded_by: replaced } : {}),
        });
      },
      async reopen(key, why, regression) {
        await mutate(feed, "task.reopen", {
          task_id: idOf(feed, key),
          why,
          regression,
        });
      },
      async recall(key, why, review) {
        const assignment =
          review?.assignmentId ??
          feed.byId.get(idOf(feed, key))?.holder?.assignment_id;
        if (!assignment) return;
        await mutate(feed, "task.recall", {
          assignment_id: assignment,
          why,
          ...(review?.splitRound ? { split_round: true } : {}),
        });
      },
      async setStrictness(key, step) {
        await mutate(feed, "strictness.set", {
          project_id: feed.projectId,
          task_id: idOf(feed, key),
          step,
        });
      },
    };
  }

  /** The stored policy, kept so a change sends back what it does not show. */
  const stored = new Map<string, Common_TaskPolicy>();

  return {
    getTeam(projectId) {
      const feed = feedOf(projectId);
      feed.team ??= loadTeam(feed).catch((error: unknown) => {
        feed.team = null;
        throw error;
      });
      return feed.team;
    },
    // The wizard's role options stay the demo's, as before S3-T6; its steps
    // on the core read the core's accounts themselves.
    getRoleOptions: () => roleOptions.getRoleOptions(),
    link,
    async getPolicy(projectId, background = false, signal) {
      const client = await liveClient();
      if (!offersTasks(client)) return null;
      const previous = stored.get(projectId);
      const { policy } = await client.request(
        "task.policy.get",
        { project_id: projectId },
        undefined,
        { background, read: true, signal },
      );
      if (!signal?.aborted && stored.get(projectId) === previous) {
        stored.set(projectId, policy);
        feedOf(projectId).required = requiredOf(policy);
      }
      return policyOf(policy);
    },
    policyRevision: (projectId) => feedOf(projectId).policyRevision[0](),
    async setPolicy(projectId, choices: MergePolicy) {
      const client = await liveClient();
      const base =
        stored.get(projectId) ??
        (await client.request("task.policy.get", { project_id: projectId }))
          .policy;
      const { policy } = await client.request("task.policy.set", {
        project_id: projectId,
        policy: withChoices(base, choices),
      });
      stored.set(projectId, policy);
      feedOf(projectId).required = requiredOf(policy);
      return policyOf(policy);
    },
    strictness: {
      offered: () =>
        core.currentClient()?.welcome.features.includes(STRICTNESS_FEATURE),
      revision(projectId) {
        const feed = feedOf(projectId);
        return feed.policyRevision[0]() + feed.toldRevision[0]();
      },
      // Whoever reads the steps of a project hears of its accounts from then on.
      read: async (projectId, background = false, signal) => {
        watchAccounts(feedOf(projectId));
        return (await liveClient()).request(
          "strictness.get",
          { project_id: projectId },
          undefined,
          { background, read: true, signal },
        );
      },
      async set(projectId, step, branch) {
        const client = untrack(core.currentClient);
        if (!client) throw new CoreNotReady("disconnected");
        await prepareOperation("strictness.set", {
          project_id: projectId,
          step,
          ...(branch === undefined ? {} : { branch }),
        }).attempt(client);
      },
    },
  };
}
