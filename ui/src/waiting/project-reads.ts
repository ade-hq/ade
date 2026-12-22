// What one project keeps for the owner, read from the core without opening
// the project: its open proposals, the questions put to the owner, and the
// tasks at the step `merge` with what `merge.check` says of each, and the
// authors of the tasks whose CI is red or stands still. The topics
// `owner_pages` and `tasks` say when to read again.
import { createSignal, type Accessor } from "solid-js";
import type { CoreClient } from "../ipc/client";
import type {
  Common_TaskMail,
  Common_TaskSummary,
  Owner_pages_proposal,
} from "../ipc/wire.generated";
import { TaskActionBlocked } from "../team/task-actions";
import { createTaskJournalActions } from "../team/task-actions-core";
import { createReader, type Queue, type Read, type Reader } from "./reader";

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

/** Who worked last on a task whose CI is red or stands still. */
interface Author {
  /** What of the task the author was asked for. */
  of: string;
  state: Read<unknown>["state"];
  roleId: string | null;
}

export interface ProjectReads {
  projectId: string;
  /** Null where the core or the project's mode has no such list. */
  proposals: Reader<Owner_pages_proposal> | null;
  questions: Reader<Common_TaskMail> | null;
  tasks: Reader<Common_TaskSummary> | null;
  checks: Accessor<ReadonlyMap<string, Check>>;
  authors: Accessor<ReadonlyMap<string, Author>>;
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

/** CI somebody has to look at: it failed, or it stands still (tasks.md 5.3). */
export function ciStuck(task: Common_TaskSummary): boolean {
  return (
    task.state === "open" &&
    !task.board?.archived_at &&
    (task.ci === "failed" ||
      task.ci_standing?.state === "not_started" ||
      task.ci_standing?.state === "no_change")
  );
}

/** A run GitHub holds until this owner approves it. */
export function ciAwaitsOwner(task: Common_TaskSummary): boolean {
  return (
    task.state === "open" &&
    !task.board?.archived_at &&
    task.ci_standing?.state === "approval" &&
    task.ci_standing.can_approve === true
  );
}

/** What of a task says whether its CI needs the owner; "" when it does not. */
function ciPart(task: Common_TaskSummary): string {
  return ciStuck(task) || ciAwaitsOwner(task)
    ? JSON.stringify([
        task.head,
        task.ci,
        task.ci_standing,
        task.holder?.assignment_id,
      ])
    : "";
}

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
  offers: { proposals: boolean; tasks: boolean },
  queues: { lists: Queue; checks: Queue },
): ProjectReads {
  let closed = false;
  let sub: number | undefined;
  let joining = false;
  // A subscription starts with a gap before it, in which another task's merge
  // may have moved the target: the next list has every check asked anew.
  let gap = false;
  // Held beside its signal: a queued check runs before the signal's flush.
  let latest: ReadonlyMap<string, Check> = new Map();
  const [checks, setChecks] = createSignal(latest);
  const putChecks = (next: ReadonlyMap<string, Check>) => {
    latest = next;
    setChecks(() => next);
  };

  let latestAuthors: ReadonlyMap<string, Author> = new Map();
  const [authors, setAuthors] = createSignal(latestAuthors);
  const putAuthors = (next: ReadonlyMap<string, Author>) => {
    latestAuthors = next;
    setAuthors(() => next);
  };

  const proposals = offers.proposals
    ? createReader(queues.lists, () =>
        readPages(async (cursor?: string) => {
          const page = await client.request("proposal.list", {
            project_id: projectId,
            state: "open",
            limit: PROPOSALS,
            ...(cursor ? { cursor } : {}),
          });
          return { rows: page.proposals, next: page.next_cursor };
        }),
      )
    : null;
  const questions = offers.tasks
    ? createReader(queues.lists, () =>
        readPages(async (before?: string) => {
          const page = await client.request("mail.list", {
            project_id: projectId,
            to_owner: true,
            unanswered: true,
            limit: QUESTIONS,
            ...(before ? { before } : {}),
          });
          return {
            rows: page.messages.filter((mail) => mail.kind === "question"),
            next: page.next,
          };
        }),
      )
    : null;
  const tasks = offers.tasks
    ? createReader(queues.lists, async () => {
        const rows = await readPages(async (before?: string) => {
          const page = await client.request("task.list", {
            project_id: projectId,
            state: "open",
            limit: TASKS,
            ...(before ? { before } : {}),
          });
          return { rows: page.tasks, next: page.next };
        });
        if (!closed) {
          checkMerges(rows, gap);
          readAuthors(rows);
          gap = false;
        }
        return rows;
      })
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
          const { check, receipt } = await merges.checkMerge(task.id);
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

  /** Reads who worked last on each task with stuck CI that changed since. */
  function readAuthors(rows: readonly Common_TaskSummary[]) {
    const next = new Map<string, Author>();
    for (const task of rows.filter(ciStuck)) {
      const of = ciPart(task);
      const before = latestAuthors.get(task.id);
      if (before?.of === of && before.state !== "failed") {
        next.set(task.id, before);
        continue;
      }
      next.set(task.id, {
        of,
        state: "loading",
        roleId: before?.roleId ?? null,
      });
      queues.checks(async () => {
        if (closed || latestAuthors.get(task.id)?.of !== of) return;
        let author: Author;
        try {
          const read = await client.request("task.get", {
            task: { task_id: task.id },
          });
          const last = read.task.assignments
            .filter(({ purpose }) => purpose === "work")
            .reduce<(typeof read.task.assignments)[number] | undefined>(
              (a, b) => (a && a.id > b.id ? a : b),
              undefined,
            );
          author = {
            of,
            state: "ready",
            roleId: last?.holder.kind === "role" ? last.holder.role_id : null,
          };
        } catch {
          author = { of, state: "failed", roleId: null };
        }
        if (!closed && latestAuthors.get(task.id)?.of === of)
          putAuthors(new Map(latestAuthors).set(task.id, author));
      });
    }
    putAuthors(next);
  }

  const readers = [proposals, questions, tasks].filter(
    (reader) => reader !== null,
  );

  function leave(id: number) {
    void client
      .request("events.unsubscribe", { sub: id })
      .catch(() => undefined);
  }

  function subscribe() {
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

  const unlisten = client.onEvent((event) => {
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
    } else if (event.name === "mail.updated") {
      const message = event.data?.message;
      if (
        message?.project_id === projectId &&
        (message.to.kind === "owner" || message.from.kind === "owner")
      )
        questions?.refresh();
    } else if (event.name === "task.updated") {
      const task = event.data?.task;
      if (!tasks || task?.project_id !== projectId) return;
      const { rows } = tasks.latest();
      const known = rows.find((row) => row.id === task.id);
      // A task that closed may have moved the branch the others merge into.
      if (task.state === "closed") checkMerges(rows, true);
      if (
        !known ||
        awaitsMerge(known) ||
        awaitsMerge(task) ||
        ciPart(known) !== ciPart(task)
      )
        tasks.refresh();
    }
  });
  subscribe();

  return {
    projectId,
    proposals,
    questions,
    tasks,
    checks,
    authors,
    retry() {
      if (sub === undefined) {
        subscribe();
        return;
      }
      for (const reader of readers)
        if (reader.latest().state === "failed") reader.refresh();
      if (tasks) {
        checkMerges(tasks.latest().rows);
        readAuthors(tasks.latest().rows);
      }
    },
    close() {
      closed = true;
      unlisten();
      for (const reader of readers) reader.close();
      if (sub !== undefined) leave(sub);
    },
  };
}
