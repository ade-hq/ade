// The core-backed TeamSource (tasks.md 9.2, S3-T6). A project's team is its
// task journal: `task.list` for the board, `mail.list` for the questions to
// the owner, `role.list` for the names. The `tasks` topic keeps it live: each
// `task.updated` replaces a row, and a task open on screen reads its whole
// record again. With a core and no tasks the board says so; it never shows
// demo data. A core without the feature has no team here, as before S3.
import { createEffect, createRoot, untrack } from "solid-js";
import { prepareOperation, type CoreClient } from "../ipc/client";
import type { Args, Mutation, Result } from "../ipc/wire";
import type {
  Common_TaskEvent,
  Common_TaskMail,
  Common_TaskMailTo,
  Common_TaskMergeCheck,
  Common_TaskPolicy,
  Common_TaskSummary,
  Wire,
} from "../ipc/wire.generated";
import type { CoreSource } from "../data/core-source";
import { strings } from "../strings";
import { createDemoTeamSource } from "./demo-team-source";
import {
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
  OwnerQuestion,
  Party,
  Team,
  TeamChange,
  TeamLink,
  TeamSource,
} from "./team-source";

/** The protocol feature of the task journal (tasks.md 7.1). */
export const TASKS_FEATURE = "tasks";

export function offersTasks(client: CoreClient): boolean {
  return client.welcome.features.includes(TASKS_FEATURE);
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
/** Changes of one task within this time read its record once. */
const SETTLE_MS = 250;
/** Open work and review read for their holder's stop after a new connection. */
const ENDED_READS = 40;

type Apply = (change: TeamChange) => void;

/** A party on screen as a mail address. */
function addressOf(party: Party): Common_TaskMailTo {
  return party.startsWith("cli:")
    ? { kind: "cli", session: party.slice(4) }
    : { kind: "role", role_id: party };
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
  watchers: Set<Apply>;
  team: Promise<Team | null> | null;
  pending: Map<string, ReturnType<typeof setTimeout>>;
  stop: (() => void) | null;
  /**
   * When the holder ended its turn without returning the task (tasks.md
   * 2.4), by task id; null once something happened after it.
   */
  ended: Map<string, string | null>;
  /** Role ids whose names the window has read. */
  named: Set<string>;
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

  function feedOf(projectId: string): Feed {
    let feed = feeds.get(projectId);
    if (!feed) {
      feed = {
        projectId,
        byId: new Map(),
        byKey: new Map(),
        opened: new Set(),
        watchers: new Set(),
        team: null,
        pending: new Map(),
        stop: null,
        ended: new Map(),
        named: new Set(),
      };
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

  /** A board row, with what the window knows of the holder's stop. */
  function row(feed: Feed, summary: Common_TaskSummary) {
    const task = summaryTask(summary, keysOf(feed));
    if (feed.ended.has(summary.id))
      task.holderEnded = feed.ended.get(summary.id) ?? null;
    return task;
  }

  /**
   * The summary has no `worker_ended`: the open work and review of the
   * project are read once, the newest first, for the roster and the board.
   */
  async function readEnded(client: CoreClient, feed: Feed) {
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
      try {
        const { task } = await client.request("task.get", {
          task: { task_id: summary.id },
        });
        const open = task.assignments.find(
          (item) => item.id === task.holder?.assignment_id,
        );
        const at = open?.worker_ended
          ? strings.team.at(open.worker_ended.at)
          : null;
        if (at === (feed.ended.get(task.id) ?? null)) continue;
        feed.ended.set(task.id, at);
        emit(feed, { kind: "task", task: row(feed, task) });
      } catch {
        // The row stays as the summary says.
      }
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
      const result = await client.request("task.list", {
        project_id: feed.projectId,
        state: "all",
        limit: PAGE,
        ...(before ? { before } : {}),
      });
      tasks.push(...result.tasks);
      if (!result.next) break;
      before = result.next;
    }
    for (const summary of tasks) remember(feed, summary);
    return tasks;
  }

  async function readQuestions(
    client: CoreClient,
    feed: Feed,
  ): Promise<OwnerQuestion[]> {
    const { messages } = await client.request("mail.list", {
      project_id: feed.projectId,
      to_owner: true,
      unanswered: true,
      limit: MAIL,
    });
    const keys = keysOf(feed);
    return messages
      .filter((mail) => mail.kind === "question")
      .map((mail) => questionOf(mail, keys));
  }

  async function readNames(
    client: CoreClient,
    feed: Feed,
  ): Promise<Record<Party, string>> {
    const names: Record<Party, string> = {};
    try {
      const { roles } = await client.request("role.list", {
        project_id: feed.projectId,
        include_removed: true,
      });
      for (const role of roles) {
        names[role.id] = role.title;
        feed.named.add(role.id);
      }
    } catch {
      // Without the roles a holder shows as an unknown agent.
    }
    return names;
  }

  /** The whole record of an opened task, with its journal, mail and check. */
  async function readDetail(client: CoreClient, feed: Feed, id: string) {
    const { task: detail } = await client.request("task.get", {
      task: { task_id: id },
    });
    remember(feed, detail);
    const [events, mail, check] = await Promise.all([
      client
        .request("task.events", { task_id: id, limit: EVENTS })
        .then((result) => result.events)
        .catch((): Common_TaskEvent[] => []),
      client
        .request("mail.list", {
          project_id: feed.projectId,
          task_id: id,
          limit: MAIL,
        })
        .then((result) => result.messages)
        .catch((): Common_TaskMail[] => []),
      detail.state === "open" && (detail.head || detail.report_id)
        ? client
            .request("merge.check", {
              project_id: feed.projectId,
              task_ids: stackOf(detail, feed.byId),
            })
            .then((result): Common_TaskMergeCheck | null => result.check)
            .catch(() => null)
        : Promise.resolve(null),
    ]);
    const task = detailTask(detail, { events, mail, check }, keysOf(feed));
    feed.ended.set(id, task.holderEnded ?? null);
    return task;
  }

  function refreshDetail(feed: Feed, id: string) {
    const waiting = feed.pending.get(id);
    if (waiting) clearTimeout(waiting);
    feed.pending.set(
      id,
      setTimeout(() => {
        feed.pending.delete(id);
        const client = untrack(core.currentClient);
        if (!client || !feed.opened.has(id)) return;
        readDetail(client, feed, id).then(
          (task) => emit(feed, { kind: "task", task }),
          () => undefined,
        );
      }, SETTLE_MS),
    );
  }

  /** Everything again: after a new connection or a lost event. */
  async function resync(client: CoreClient, feed: Feed) {
    const [tasks, questions, names] = await Promise.all([
      readTasks(client, feed),
      readQuestions(client, feed).catch(() => null),
      readNames(client, feed),
    ]);
    emit(feed, { kind: "names", names });
    for (const summary of tasks)
      emit(feed, { kind: "task", task: row(feed, summary) });
    if (questions) emit(feed, { kind: "questions", questions });
    for (const id of feed.opened) refreshDetail(feed, id);
    await readEnded(client, feed);
  }

  function onEvent(
    client: CoreClient,
    feed: Feed,
    event: Wire["subscriptionEvent"],
  ) {
    if (event.name === "task.updated") {
      const summary = event.data.task;
      if (summary.project_id !== feed.projectId) return;
      remember(feed, summary);
      // A journal row after the stop means the holder went on (tasks.md 2.4).
      const journal = event.data.event;
      if (journal?.kind === "worker_ended")
        feed.ended.set(summary.id, strings.team.at(journal.at));
      else if (journal) feed.ended.set(summary.id, null);
      emit(feed, { kind: "task", task: row(feed, summary) });
      if (feed.opened.has(summary.id)) refreshDetail(feed, summary.id);
      // A holder started after the board loaded is new to the window.
      const holder = summary.holder?.holder;
      if (holder?.kind === "role" && !feed.named.has(holder.role_id))
        void readNames(client, feed).then((names) =>
          emit(feed, { kind: "names", names }),
        );
    } else if (event.name === "mail.updated") {
      const mail = event.data.message;
      if (mail.project_id !== feed.projectId) return;
      if (mail.task_id && feed.opened.has(mail.task_id))
        refreshDetail(feed, mail.task_id);
      if (mail.to.kind === "owner" || mail.from.kind === "owner")
        void readQuestions(client, feed).then(
          (questions) => emit(feed, { kind: "questions", questions }),
          () => undefined,
        );
    }
  }

  /** Follows the project's `tasks` topic on each live connection. */
  function follow(feed: Feed) {
    return createRoot((dispose) => {
      createEffect(core.currentClient, (client) => {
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
            sub = undefined;
            void open();
          } else if ("ev" in event) onEvent(client, feed, event);
        });
        void open();
        return () => {
          active = false;
          unlisten();
          if (sub !== undefined) leave(sub);
        };
      });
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
    const questions = await readQuestions(client, feed).catch(() => []);
    const keys = keysOf(feed);
    return {
      agents: [],
      tasks: tasks.map((summary) => summaryTask(summary, keys)),
      models: noModels,
      accounts: [],
      questions,
      names,
      live: true,
    };
  }

  async function mutate<K extends Mutation>(
    op: K,
    args: Args<K>,
  ): Promise<Result<K>> {
    const client = await liveClient();
    return prepareOperation(op, args).attempt(client);
  }

  function idOf(feed: Feed, key: string): string {
    const id = feed.byKey.get(key);
    if (!id) throw new Error(`The window does not know task ${key}`);
    return id;
  }

  function link(projectId: string): TeamLink {
    const feed = feedOf(projectId);
    return {
      watch(apply) {
        feed.watchers.add(apply);
        feed.stop ??= follow(feed);
        return () => {
          feed.watchers.delete(apply);
          if (feed.watchers.size > 0) return;
          feed.stop?.();
          feed.stop = null;
        };
      },
      open(key) {
        const id = feed.byKey.get(key);
        if (!id) return;
        feed.opened.add(id);
        refreshDetail(feed, id);
      },
      async report(reportId) {
        const client = await liveClient();
        const { text } = await client.request("task.report", {
          report_id: reportId,
        });
        return text;
      },
      async answer(question, text) {
        const taskId = question.taskId
          ? feed.byKey.get(question.taskId)
          : undefined;
        await mutate("mail.send", {
          project_id: projectId,
          to: addressOf(question.from),
          kind: "answer",
          text,
          reply_to: question.id,
          ...(taskId ? { task_id: taskId } : {}),
        });
      },
      async write(key, text) {
        const id = idOf(feed, key);
        const holder = feed.byId.get(id)?.holder?.holder;
        if (!holder) return;
        await mutate("mail.send", {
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
        await mutate("task.close", {
          task_id: idOf(feed, key),
          outcome,
          // The owner's close withdraws what is still open under the task.
          withdraw: true,
          ...(note.trim() ? { note: note.trim() } : {}),
          ...(replaced ? { superseded_by: replaced } : {}),
        });
      },
      async reopen(key, why, regression) {
        await mutate("task.reopen", {
          task_id: idOf(feed, key),
          why,
          regression,
        });
      },
      async recall(key, why) {
        const id = idOf(feed, key);
        const assignment = feed.byId.get(id)?.holder?.assignment_id;
        if (!assignment) return;
        await mutate("task.recall", { assignment_id: assignment, why });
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
    async getPolicy(projectId) {
      const client = await liveClient();
      if (!offersTasks(client)) return null;
      const { policy } = await client.request("task.policy.get", {
        project_id: projectId,
      });
      stored.set(projectId, policy);
      return policyOf(policy);
    },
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
      return policyOf(policy);
    },
  };
}
