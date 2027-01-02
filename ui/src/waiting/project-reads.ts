// What one project keeps for the owner, read from the core without opening
// the project: its open proposals, the questions put to the owner, and the
// tasks at the step `merge` with what `merge.check` says of each. The topics
// `owner_pages` and `tasks` say when to read again.
import { createSignal, type Accessor } from "solid-js";
import { createPacer, LIMITS_MS } from "../usage/refresh";
import { CoreError, type CoreClient } from "../ipc/client";
import type {
  Common_StrictnessPlace,
  Common_TaskMail,
  Common_TaskSummary,
  Common_Terminal,
  Owner_pages_proposal,
} from "../ipc/wire.generated";
import { lostPlaces } from "../overview/strictness";
import { watchMakers } from "../team/core-team-source";
import { TaskActionBlocked } from "../team/task-actions";
import { createTaskJournalActions } from "../team/task-actions-core";
import { raisedToOwner } from "./raised";
import { createReader, type Queue, type Reader } from "./reader";

/** The most rows a page of each list may hold (the operations' schemas). */
const PROPOSALS = 20;
const QUESTIONS = 200;
const TASKS = 500;

type Verdict = "checking" | "ready" | "waits" | "failed";
interface Check {
  /** What of the task the check was asked for. */
  of: string;
  verdict: Verdict;
}

/** A project whose steps ask for a second provider it no longer has. */
export interface LostProvider {
  /** The project's. */
  id: string;
  places: readonly Common_StrictnessPlace[];
}

export interface ClaudeCopyApproval {
  id: string;
  projectId: string;
  revision: number;
  accounts: readonly string[];
}

export interface ProjectReads {
  projectId: string;
  /** Null where the core or the project's mode has no such list. */
  proposals: Reader<Owner_pages_proposal> | null;
  questions: Reader<Common_TaskMail> | null;
  /** What happened to tasks and is not read, once the owner has to know. */
  unread: Reader<Common_TaskMail> | null;
  tasks: Reader<Common_TaskSummary> | null;
  /** Tasks with something left out that the person has not seen, closed ones too. */
  notDone: Reader<Common_TaskSummary> | null;
  /** One row or none. */
  lostProvider: Reader<LostProvider> | null;
  copyApproval: Reader<ClaudeCopyApproval> | null;
  checks: Accessor<ReadonlyMap<string, Check>>;
  /** Reads what failed again. */
  retry(): void;
  close(): void;
}

/** A task the lead has a passing review for: its merge may wait for the owner. */
export function awaitsMerge(task: Common_TaskSummary): boolean {
  return (
    task.state === "open" &&
    task.step === "merge" &&
    task.head !== null &&
    !task.board?.archived_at
  );
}

function checkedPart(task: Common_TaskSummary): string {
  return JSON.stringify([task.head, task.ci, task.stacked_on, task.updated_at]);
}

/**
 * Whether only the owner can move the task's CI (tasks.md 5.3): a run waits
 * for an approval the owner can give, or CI failed or stands still and none of
 * the roles that were told runs. A core that does not name them leaves the
 * second open, and then nothing is claimed.
 */
export function ciAwaitsOwner(
  task: Common_TaskSummary,
  runs: (roleId: string) => boolean,
): boolean {
  if (task.state !== "open" || task.board?.archived_at) return false;
  if (task.ci_standing?.state === "approval")
    return task.ci_standing.can_approve === true;
  return task.ci_told !== undefined && !task.ci_told.some(runs);
}

/**
 * Whether work in the project can wait for a review: it has an open task or an
 * agent at work. In a quiet project nothing waits, whatever its step asks for.
 */
export const inUse = (
  tasks: readonly Common_TaskSummary[],
  terminals: readonly Common_Terminal[],
): boolean =>
  tasks.some(({ state, board }) => state === "open" && !board?.archived_at) ||
  terminals.some(
    ({ agent, state }) =>
      agent &&
      agent.state !== "ended" &&
      (state === "running" || state === "starting"),
  );

/**
 * What a return left out and the person has not seen (strictness.md 6). A
 * press names the list by its `at`, so the same items of a later return differ.
 */
const leftOut = (task: Common_TaskSummary | undefined): string =>
  task?.not_done?.items?.length && !task.not_done.seen_at
    ? JSON.stringify([task.not_done.at, task.not_done.items, task.title])
    : "";

/**
 * What of a task «Обзор» shows from the list as it was read: its CI, who
 * holds it, its title, and whether it is open and not put away.
 */
const shownPart = (task: Common_TaskSummary) =>
  JSON.stringify([
    task.ci_told,
    task.ci_standing,
    task.holder?.holder,
    task.title,
    task.state,
    Boolean(task.board?.archived_at),
  ]);

async function readPages<Row, Cursor>(
  read: (
    cursor: Cursor | undefined,
  ) => Promise<{ rows: readonly Row[]; next: Cursor | null }>,
): Promise<Row[]> {
  const all: Row[] = [];
  let cursor: Cursor | undefined;
  do {
    const { rows, next } = await read(cursor);
    all.push(...rows);
    cursor = next ?? undefined;
  } while (cursor !== undefined);
  return all;
}

export function openProjectReads(
  client: CoreClient,
  projectId: string,
  offers: {
    proposals: boolean;
    tasks: boolean;
    notDone?: boolean;
    strictness?: boolean;
    copyApproval?: boolean;
  },
  queues: { lists: Queue; checks: Queue },
  /** The same on the connection before: its rows stand until the new answers. */
  before?: ProjectReads,
): ProjectReads {
  let closed = false;
  let sub: number | undefined;
  let joining = false;
  // A subscription starts with a gap before it, in which another task's merge
  // may have moved the target: the next list has every check asked anew.
  let gap = false;
  // Held beside its signal: a queued check runs before the signal's flush.
  let latest: ReadonlyMap<string, Check> = before?.checks() ?? new Map();
  const [checks, setChecks] = createSignal(latest);
  const putChecks = (next: ReadonlyMap<string, Check>) => {
    latest = next;
    setChecks(() => next);
  };

  const proposals = offers.proposals
    ? createReader(
        queues.lists,
        () =>
          readPages(async (cursor?: string) => {
            const page = await client.request(
              "proposal.list",
              {
                project_id: projectId,
                state: "open",
                limit: PROPOSALS,
                ...(cursor ? { cursor } : {}),
              },
              undefined,
              { background: true },
            );
            return { rows: page.proposals, next: page.next_cursor };
          }),
        before?.proposals?.latest().rows,
      )
    : null;
  const questions = offers.tasks
    ? createReader(
        queues.lists,
        () =>
          readPages(async (before?: string) => {
            const page = await client.request(
              "mail.list",
              {
                project_id: projectId,
                to_owner: true,
                unanswered: true,
                limit: QUESTIONS,
                ...(before ? { before } : {}),
              },
              undefined,
              { background: true },
            );
            return {
              rows: page.messages.filter((mail) => mail.kind === "question"),
              next: page.next,
            };
          }),
        before?.questions?.latest().rows,
      )
    : null;
  const unread = offers.tasks
    ? createReader(
        queues.lists,
        async () => {
          try {
            return await readPages(async (before?: string) => {
              const page = await client.request(
                "mail.list",
                {
                  project_id: projectId,
                  unread_raised: true,
                  limit: QUESTIONS,
                  ...(before ? { before } : {}),
                },
                undefined,
                { background: true },
              );
              return {
                rows: page.messages.filter(
                  (mail) => mail.kind === "notice" && raisedToOwner(mail),
                ),
                next: page.next,
              };
            });
          } catch (error) {
            // A core from before this list does not know the argument: nothing
            // goes up there, so nobody is to be named.
            if (error instanceof CoreError && error.code === "invalid_argument")
              return [];
            throw error;
          }
        },
        before?.unread?.latest().rows,
      )
    : null;
  const tasks = offers.tasks
    ? createReader(
        queues.lists,
        async () => {
          const rows = await readPages(async (before?: string) => {
            const page = await client.request(
              "task.list",
              {
                project_id: projectId,
                state: "open",
                limit: TASKS,
                ...(before ? { before } : {}),
              },
              undefined,
              { background: true },
            );
            return { rows: page.tasks, next: page.next };
          });
          if (!closed) {
            checkMerges(rows, gap);
            gap = false;
          }
          return rows;
        },
        before?.tasks?.latest().rows,
      )
    : null;

  const notDone =
    offers.tasks && offers.notDone
      ? createReader(
          queues.lists,
          () =>
            readPages(async (before?: string) => {
              const page = await client.request(
                "task.list",
                {
                  project_id: projectId,
                  state: "all",
                  not_done: true,
                  limit: TASKS,
                  ...(before ? { before } : {}),
                },
                undefined,
                { background: true },
              );
              return { rows: page.tasks, next: page.next };
            }),
          before?.notDone?.latest().rows,
        )
      : null;

  const lostProvider =
    offers.tasks && offers.strictness
      ? createReader(
          queues.lists,
          async () => {
            const read = await client.request(
              "strictness.get",
              {
                project_id: projectId,
              },
              undefined,
              { background: true },
            );
            const places = lostPlaces(read);
            return places.length ? [{ id: projectId, places }] : [];
          },
          before?.lostProvider?.latest().rows,
        )
      : null;

  // The task's own view asks the same way before its «approve» (tasks.md 5.4).
  const merges = createTaskJournalActions({
    projectId,
    client: () => client,
    ready: () => !closed,
    version: (id) => latest.get(id)?.of ?? "",
    summaries: () => [],
    refresh: () => undefined,
  });

  function settle(id: string, of: string, verdict: Verdict) {
    if (!closed && latest.get(id)?.of === of)
      putChecks(new Map(latest).set(id, { of, verdict }));
  }

  /** Checks each task at the step `merge` whose state is new since its check. */
  function checkMerges(rows: readonly Common_TaskSummary[], anew = false) {
    const next = new Map<string, Check>();
    for (const task of rows.filter(awaitsMerge)) {
      const of = checkedPart(task);
      const before = latest.get(task.id);
      if (!anew && before?.of === of && before.verdict !== "failed") {
        next.set(task.id, before);
        continue;
      }
      // A row that was ready stays until the new check has answered.
      const shown = before?.verdict === "ready" ? "ready" : "checking";
      next.set(task.id, { of, verdict: shown });
      queues.checks(async () => {
        if (closed || latest.get(task.id)?.of !== of) return;
        try {
          const { check, receipt } = await merges.checkMerge(task.id, true);
          settle(task.id, of, check.ready && !receipt ? "ready" : "waits");
        } catch (error) {
          // A task that moved on meanwhile is checked again by its own event.
          settle(
            task.id,
            of,
            error instanceof TaskActionBlocked ? "waits" : "failed",
          );
        }
      });
    }
    putChecks(next);
  }

  const copyReader: Reader<ClaudeCopyApproval> | null = offers.copyApproval
    ? createReader(
        queues.lists,
        async () => {
          const answer = await client.request("account.plan.get", {
            project_id: projectId,
          });
          const scope = answer.claude_copy_accounts;
          if (
            !answer.plan?.auto_move ||
            !scope?.ask ||
            scope.eligible.length === 0 ||
            scope.eligible.every((id) => scope.approved.includes(id))
          )
            return [];
          return [
            {
              id: `claude-copy:${projectId}`,
              projectId,
              revision: answer.revision,
              accounts: scope.eligible,
            },
          ];
        },
        before?.copyApproval?.latest().rows,
      )
    : null;
  function pacedCopyReader(
    reader: Reader<ClaudeCopyApproval>,
  ): Reader<ClaudeCopyApproval> {
    const pacer = createPacer(LIMITS_MS, reader.refresh);
    return {
      ...reader,
      refresh: pacer.poke,
      close() {
        pacer.stop();
        reader.close();
      },
    };
  }
  const copyApproval = copyReader && pacedCopyReader(copyReader);
  const readers = [
    proposals,
    questions,
    unread,
    tasks,
    notDone,
    lostProvider,
    copyApproval,
  ].filter((reader) => reader !== null);

  function leave(id: number) {
    void client
      .request("events.unsubscribe", { sub: id })
      .catch(() => undefined);
  }

  function subscribe() {
    if (!proposals && !questions) {
      copyApproval?.refresh();
      return;
    }
    if (joining) return;
    joining = true;
    for (const reader of readers)
      if (reader.latest().state === "failed") reader.mark("loading");
    // In its turn: the core takes 64 requests at once (core-ipc.md 2.4), and
    // there may be more projects than that.
    queues.lists(async () => {
      if (closed) return;
      try {
        await client.request(
          "events.subscribe",
          {
            topics: [
              ...(proposals ? (["owner_pages"] as const) : []),
              ...(questions ? (["tasks"] as const) : []),
            ],
            project_id: projectId,
          },
          (reply) => {
            if (closed) leave(reply.sub);
            else sub = reply.sub;
          },
        );
        // Neither topic has a snapshot: the lists are read after subscribing.
        gap = true;
        for (const reader of readers) reader.refresh();
      } catch {
        for (const reader of readers) reader.mark("failed");
      } finally {
        joining = false;
      }
    });
  }

  const changesMakers = watchMakers(projectId);
  const unlisten = client.onEvent((event) => {
    if (changesMakers(event)) lostProvider?.refresh();
    if (
      ((event.name === "account.updated" || event.name === "account.added") &&
        event.data?.account.client === "claude_code") ||
      event.name === "account.removed" ||
      (event.name === "account.project.updated" &&
        event.data?.settings.project_id === projectId)
    )
      copyApproval?.refresh();
    if (!("sub" in event) || sub === undefined || event.sub !== sub) return;
    if (event.name === "events.lagged") {
      sub = undefined;
      subscribe();
    } else if (event.name === "owner_pages.changed") {
      if (
        event.data.project_id === projectId &&
        event.data.section !== "decisions"
      )
        proposals?.refresh();
    } else if (event.name === "strictness.updated") {
      if (event.data.project_id === projectId) lostProvider?.refresh();
    } else if (event.name === "mail.updated") {
      const message = event.data?.message;
      if (message?.project_id !== projectId) return;
      const raised = raisedToOwner(message);
      if (raised && message.kind === "notice") unread?.refresh();
      else if (
        raised ||
        message.to.kind === "owner" ||
        message.from.kind === "owner"
      )
        questions?.refresh();
    } else if (event.name === "task.updated") {
      const task = event.data?.task;
      if (!tasks || task?.project_id !== projectId) return;
      // The end of the work closes what went up, and no message says so.
      for (const reader of [questions, unread])
        if (
          reader
            ?.latest()
            .rows.some(
              (mail) => raisedToOwner(mail) && mail.task_id === task.id,
            )
        )
          reader.refresh();
      const listed = notDone?.latest().rows.find((row) => row.id === task.id);
      if (leftOut(listed) !== leftOut(task)) notDone?.refresh();
      const { rows } = tasks.latest();
      const known = rows.find((row) => row.id === task.id);
      // A task that closed may have moved the branch the others merge into.
      if (task.state === "closed") checkMerges(rows, true);
      if (
        !known ||
        awaitsMerge(known) ||
        awaitsMerge(task) ||
        shownPart(known) !== shownPart(task)
      )
        tasks.refresh();
    }
  });
  subscribe();

  return {
    projectId,
    proposals,
    questions,
    unread,
    tasks,
    notDone,
    lostProvider,
    copyApproval,
    checks,
    retry() {
      if (sub === undefined) {
        subscribe();
        return;
      }
      for (const reader of readers)
        if (reader.latest().state === "failed") reader.refresh();
      if (tasks) checkMerges(tasks.latest().rows);
    },
    close() {
      closed = true;
      unlisten();
      for (const reader of readers) reader.close();
      if (sub !== undefined) leave(sub);
    },
  };
}
