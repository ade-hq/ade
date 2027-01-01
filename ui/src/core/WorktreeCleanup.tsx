// ADE-545, ADE-935: above the folders of «Worktree» one line of what can go,
// under them the removals of the last 30 days, and for a folder's own row why it
// stays and the person's pin (worktree-cleanup.ts).
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
} from "solid-js";
import type { CoreActions, Worktree } from "../data/projects-source";
import { lastSegment } from "../format";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Worktrees_CleanupLogEntry } from "../ipc/wire.generated";
import { createChangeEffect } from "../on-change";
import { Saving } from "../shell/Saving";
import { language, strings } from "../strings";
import { terminalName } from "../terminal/agents";
import { formatDecimalSize } from "../usage/local-model-size";
import type { FolderTaskRead } from "./WorktreePeople";
import { describeError } from "./errors";
import { ErrorMessage, createAction, createAnswerView } from "./parts";
import {
  CLEANUP_FEATURE,
  freedBy,
  groupOf,
  isTicked,
  outcomeLine,
  readPlan,
  reasonLines,
  refusedFolder,
  removedBy,
  shownAs,
  type Choice,
  type CleanupFolder,
  type CleanupNames,
  type CleanupPlan,
} from "./worktree-cleanup";
import { namesakeMarks } from "./worktree-table";
import { probe } from "../ade-1238";
import "./worktree-cleanup.css";

const words = strings.core.worktrees;
const text = words.cleanup;

/** The most that `worktree.cleanup.log` answers at once. */
const LOG_LIMIT = 100;

/** Folders that the line on top names before «и ещё N». */
const LINKED = 3;

const live = (core: CoreActions) => core.terminalClient() !== undefined;

/** Whether the core has the cleanup; without a connection, whether it had. */
export const createOffer = (core: CoreActions) =>
  createMemo<boolean>((had) => {
    const client = core.terminalClient();
    return client
      ? client.welcome.features.includes(CLEANUP_FEATURE)
      : (had ?? false);
  });

/** «Не убирать эту папку» in a folder's own row. */
export function WorktreePin(props: { core: CoreActions; worktree: Worktree }) {
  const action = createAction(props.core);
  const answer = createAnswerView(action.error, action.running);
  const offered = createOffer(props.core);
  // Drawn while it is saved: Solid writes `checked` anew when another attribute of the box changes.
  const [chosen, setChosen] = createSignal<boolean>();
  let sending = false;
  const pin = async (input: HTMLInputElement) => {
    const pinned = input.checked;
    const client = props.core.terminalClient();
    let done = false;
    if (client && !sending) {
      sending = true;
      setChosen(pinned);
      done = await action.run(
        () =>
          client.request("worktree.pin", {
            worktree_id: props.worktree.id,
            pinned,
          }),
        "shown",
      );
      setChosen(undefined);
      sending = false;
    }
    // The core's own event changes the row; a refusal leaves it as it was.
    if (!done) input.checked = props.worktree.pinned === true;
  };
  return (
    <Show when={offered() && props.worktree.location !== "main"}>
      <div class="wt-pin">
        <label>
          <input
            type="checkbox"
            checked={chosen() ?? props.worktree.pinned === true}
            disabled={!live(props.core)}
            aria-disabled={action.running() ? "true" : undefined}
            onClick={(event) => {
              if (action.running()) event.preventDefault();
            }}
            onChange={(event) => void pin(event.currentTarget)}
          />
          <span>{text.pin}</span>
        </label>
        <Saving now={action.running()} />
        <Show when={props.worktree.pinned}>
          <span class="badge">{text.pinned}</span>
        </Show>
        <Show when={live(props.core) && action.error()}>
          {(error) => (
            <ErrorMessage error={error()} plain place={answer.place} />
          )}
        </Show>
      </div>
    </Show>
  );
}

export interface Row {
  worktree: Worktree;
  folder: CleanupFolder;
}

interface Outcome {
  removed: number;
  size: number | null;
}

/** What the page has read of the project's folders, and the removals. */
export function createCleanup(props: CleanupProps) {
  const [plan, setPlan] = createSignal<CleanupPlan | null>(null);
  const [checked, setChecked] = createSignal<number | null>(null);
  const [failure, setFailure] = createSignal<{ cause: unknown } | null>(null);
  const [agents, setAgents] = createSignal<ReadonlyMap<string, string>>(
    new Map(),
  );
  const [choices, setChoices] = createSignal<ReadonlyMap<string, Choice>>(
    new Map(),
  );
  const [refused, setRefused] = createSignal<
    ReadonlyMap<string, readonly string[]>
  >(new Map());
  const [removing, setRemoving] = createSignal<{
    done: number;
    total: number;
  } | null>(null);
  const [outcome, setOutcome] = createSignal<Outcome | null>(null);
  /** Counts the removals of this page, for the history. */
  const [runs, setRuns] = createSignal(0);

  const folders = createMemo(() =>
    (props.core.worktrees(props.projectId) ?? []).filter(
      (item) => item.location !== "main",
    ),
  );
  const marks = createMemo(() => namesakeMarks(folders(), props.title));
  const taskKeys = createMemo(() => {
    const read = props.tasks;
    return new Map(
      read === null || read === "failed"
        ? []
        : read.flatMap((task) =>
            task.recordId ? [[task.recordId, task.id] as const] : [],
          ),
    );
  });
  const names: CleanupNames = {
    terminal: (id) => {
      const found = props.core.terminal(id);
      return found && terminalName(found);
    },
    agent: (id) => agents().get(id),
    task: (id) => taskKeys().get(id),
  };

  // One reading at a time. What changes meanwhile is read again after it, and
  // nothing is read while folders are being removed.
  let stale: Set<string> | "all" = new Set();
  let busy = false;
  let running = false;

  // One folder is also judged beside that reading. The answer asked last counts,
  // whichever comes last.
  let asked = 0;
  let whole = 0;
  const judged = new Map<string, { asked: number; folder: CleanupFolder }>();
  const newest = () =>
    new Map([...judged].map(([id, { folder }]) => [id, folder] as const));
  function land(
    mine: number,
    ids: readonly string[] | null,
    found: ReadonlyMap<string, CleanupFolder>,
  ) {
    const newer = (id: string) => (judged.get(id)?.asked ?? whole) > mine;
    for (const id of ids ?? [...judged.keys()])
      if (!newer(id)) judged.delete(id);
    for (const [id, folder] of found)
      if (!newer(id)) judged.set(id, { asked: mine, folder });
    if (!ids) whole = Math.max(whole, mine);
  }

  async function read(client: CoreClient, ids: readonly string[] | null) {
    const mine = ++asked;
    if (!ids) setChecked(0);
    try {
      const found = await readPlan(client, props.projectId, ids, (count) => {
        if (!ids) setChecked(count);
      });
      land(mine, ids, found.folders);
      if (
        [...newest().values()].some((item) => item.reason === "will_resume")
      ) {
        const { roles } = await client.request("role.list", {
          project_id: props.projectId,
        });
        const titles = new Map<string, string[]>();
        for (const { worktree_id: id, title } of roles)
          if (id) titles.set(id, [...(titles.get(id) ?? []), title]);
        setAgents(
          new Map(
            [...titles].flatMap(([id, found]) =>
              found.length === 1 ? [[id, found.join()] as const] : [],
            ),
          ),
        );
      }
      setPlan({ ...found, folders: newest() });
      setFailure(null);
    } finally {
      if (!ids) setChecked(null);
    }
  }

  async function work() {
    if (busy) return;
    busy = true;
    try {
      while (!running && (stale === "all" || stale.size > 0)) {
        const client = props.core.terminalClient();
        // The next connection reads everything again.
        if (!client) return;
        const listed = new Set(folders().map((item) => item.id));
        const ids: string[] | null =
          stale === "all" ? null : [...stale].filter((id) => listed.has(id));
        stale = new Set();
        try {
          if (!ids || ids.length > 0) await read(client, ids);
        } catch (cause) {
          // One of them went between the two requests.
          if (ids && cause instanceof CoreError && cause.code === "not_found")
            stale = "all";
          else setFailure({ cause });
        }
      }
    } finally {
      busy = false;
    }
  }

  /** Judges one folder again, so nothing that has ended holds a person. */
  async function judge(id: string): Promise<CleanupFolder | null> {
    const client = props.core.terminalClient();
    if (!client || !plan()) return null;
    const mine = ++asked;
    const found = await readPlan(client, props.projectId, [id]);
    // What an earlier connection said is no answer on this one.
    if (props.core.terminalClient() !== client) return judge(id);
    land(mine, [id], found.folders);
    setPlan((shown) => shown && { ...shown, folders: newest() });
    return judged.get(id)?.folder ?? null;
  }

  const ask = (ids: "all" | Iterable<string>) => {
    stale =
      ids === "all" || stale === "all" ? "all" : new Set([...stale, ...ids]);
    void work();
  };

  // Each time Git was read, and never before: the plan compares a folder with
  // the core's row and does not renew it.
  createEffect(
    () => props.listed,
    (listed) => {
      setRefused(new Map());
      if (listed > 0) ask("all");
    },
  );
  // A pin, a new folder, or a removal from a folder's own row.
  createEffect(
    () =>
      new Map(
        folders().map((item) => [
          item.id,
          [item.state, item.branch, item.pinned].join(),
        ]),
      ),
    (now, before) => {
      if (!before || props.listed === 0) return;
      const changed = [...now].filter(([id, was]) => before.get(id) !== was);
      if (changed.length > 0) ask(changed.map(([id]) => id));
    },
  );

  // The core looked at the folders by itself.
  createEffect(
    () => props.core.cleanupPass(props.projectId),
    (pass) => {
      if (pass && props.listed > 0) ask("all");
    },
  );

  const rows = createMemo((): Row[] => {
    const known = plan();
    return known
      ? folders().flatMap((worktree) => {
          const folder = known.folders.get(worktree.id);
          return folder ? [{ worktree, folder }] : [];
        })
      : [];
  });
  // ADE-1238: every row of the list asks for its own, so by id and not by a
  // walk through all of them.
  const rowOf = createMemo(
    () => new Map(rows().map((row) => [row.worktree.id, row] as const)),
  );
  const ticked = ({ worktree: { id }, folder }: Row) =>
    isTicked(folder, choices().get(id), refused().has(id));

  async function remove(chosen: readonly Row[]) {
    if (running) return;
    running = true;
    setOutcome(null);
    setRefused(new Map());
    const operations: string[] = [];
    const left = new Map<string, readonly string[]>();
    let done = 0;
    for (const { worktree, folder } of chosen) {
      setRemoving({ done, total: chosen.length });
      let operation = "";
      try {
        await props.core.cleanWorktree(
          {
            worktreeId: worktree.id,
            branch: folder.branch,
            head: folder.head,
          },
          (id) => (operation = id),
        );
        operations.push(operation);
      } catch (error) {
        // Without an answer nobody knows whether it went. The next connection
        // reads the folders again.
        if (!(error instanceof CoreError)) break;
        const known = plan();
        const answer =
          error.code === "worktree_kept" && known
            ? refusedFolder(folder, error.payload.details)
            : null;
        left.set(
          worktree.id,
          answer && known
            ? reasonLines(answer, known, names)
            : [describeError(error, true).text],
        );
      }
      done += 1;
    }
    const size = await freed(operations);
    // Which of them were cut off is known only from a new judgement.
    const client = props.core.terminalClient();
    if (client && left.size > 0)
      await read(client, [...left.keys()]).catch(() => undefined);
    setRefused(left);
    if (operations.length > 0 || left.size > 0)
      setOutcome({ removed: operations.length, size });
    setRemoving(null);
    setRuns((count) => count + 1);
    running = false;
    ask(left.keys());
  }

  async function freed(operations: readonly string[]) {
    const client = props.core.terminalClient();
    if (!client || operations.length === 0) return null;
    try {
      const { entries } = await client.request("worktree.cleanup.log", {
        project_id: props.projectId,
        limit: LOG_LIMIT,
      });
      return freedBy(entries, operations);
    } catch {
      return null;
    }
  }

  return {
    plan,
    /** How many folders are judged while all of them are read. */
    checked,
    total: () => folders().length,
    failure,
    rows,
    /** A folder's row, once the core has judged it. */
    row: (id: string) =>
      probe.repair
        ? rowOf().get(id)
        : rows().find((row) => row.worktree.id === id),
    ticked,
    tick(row: Row, value: boolean) {
      setChoices((all) =>
        new Map(all).set(row.worktree.id, {
          reason: row.folder.reason,
          ticked: value,
        }),
      );
    },
    /** Why the folder stays, and first what the last removal said of it. */
    why({ worktree: { id }, folder }: Row): string[] {
      const known = plan();
      const left = refused().get(id);
      return [
        ...new Set([
          // One that was cut off says so in its own words.
          ...(left && !folder.partly_removed ? [text.notRemoved] : []),
          ...(left ?? []),
          ...(known ? reasonLines(folder, known, names) : []),
        ]),
      ];
    },
    /** The last removal from this page left the folder. */
    refused: ({ worktree: { id } }: Row) => refused().has(id),
    title: (worktree: Worktree) => props.title(worktree),
    /** Told after the title, where another folder has the same one. */
    mark: ({ id }: Worktree) => marks().get(id),
    judge,
    remove,
    removing,
    outcome,
    runs,
    names,
  };
}

export type Cleanup = ReturnType<typeof createCleanup>;

interface CleanupProps {
  core: CoreActions;
  projectId: string;
  /**
   * How many times Git was read since the tab is on the page; 0 as well where
   * the core has no cleanup, and then nothing is asked.
   */
  listed: number;
  tasks: FolderTaskRead;
  /** What the page calls a folder. */
  title: (worktree: Worktree) => string;
}

function History(props: {
  core: CoreActions;
  projectId: string;
  names: CleanupNames;
  /** Changes when there may be a new removal. */
  version: string;
  lastCheck: string | null;
}) {
  const [open, setOpen] = createSignal(false);
  const [entries, setEntries] = createSignal<
    readonly Worktrees_CleanupLogEntry[] | null
  >(null);
  const [next, setNext] = createSignal<string | null>(null);
  const reading = createAction(props.core);
  let turn = 0;
  const read = (client: CoreClient, before: string | null) =>
    reading.run(async () => {
      const mine = ++turn;
      const page = await client.request("worktree.cleanup.log", {
        project_id: props.projectId,
        ...(before ? { before } : {}),
      });
      if (mine !== turn) return;
      setEntries((shown) => [
        ...(before ? (shown ?? []) : []),
        ...page.entries,
      ]);
      setNext(page.next);
    }, "shown");
  createChangeEffect(
    () => {
      const client = open() ? props.core.terminalClient() : undefined;
      return client ? ([client, props.version] as const) : null;
    },
    (source) => {
      if (source) void read(source[0], null);
    },
  );
  const facts = (entry: Worktrees_CleanupLogEntry) =>
    [
      ...entry.task_ids.flatMap((id) => props.names.task(id) ?? []),
      text.removedAt(entry.at),
      entry.freed_bytes !== null
        ? formatDecimalSize(entry.freed_bytes, language())
        : entry.outcome === "removed"
          ? text.sizeUnknown
          : "",
      removedBy(entry.by),
    ]
      .filter(Boolean)
      .join(", ");
  return (
    <details
      class="wt-cleanup-history"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>{text.history}</summary>
      <p class="muted">
        {text.byItself}{" "}
        <Show when={props.lastCheck}>
          {(time) => <span>{text.lastCheck(time())}</span>}
        </Show>
      </p>
      <Show when={live(props.core) && reading.error()}>
        {(error) => <ErrorMessage error={error()} plain />}
      </Show>
      <Show when={entries()}>
        {(list) => (
          <Show
            when={list().length > 0}
            fallback={<p class="muted">{text.historyEmpty}</p>}
          >
            <ul>
              <For each={list()}>
                {(entry) => (
                  <li class="wt-cleanup-row" data-removed={entry.outcome}>
                    <span class="wt-cleanup-name" translate="no">
                      {lastSegment(entry.path)}
                    </span>
                    <div class="wt-cleanup-why">
                      <p>{facts(entry)}</p>
                      <Show when={outcomeLine(entry)}>
                        {(line) => <p>{line()}</p>}
                      </Show>
                    </div>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        )}
      </Show>
      <Show when={next()}>
        {(before) => (
          <button
            type="button"
            class="quiet"
            disabled={reading.running() || !live(props.core)}
            onClick={() => {
              const client = props.core.terminalClient();
              if (client) void read(client, before());
            }}
          >
            {text.historyMore}
          </button>
        )}
      </Show>
    </details>
  );
}

/**
 * One line above the folders: what can go, with a button only then. The button
 * opens the list to choose from, which is also the question.
 */
export function CleanupLine(props: {
  core: CoreActions;
  cleanup: Cleanup;
  /** Leads to the folder's own row. */
  onFolder: (worktree: Worktree) => void;
}) {
  // The question stands on what it showed, and the folders are read on under it.
  // One that comes later is not chosen, and one that changed no longer is.
  const [asked, setAsked] = createSignal<ReadonlyMap<
    string,
    { shown: string; ticked: boolean }
  > | null>(null);
  let openButton: HTMLButtonElement | undefined;
  let summary: HTMLParagraphElement | undefined;
  const { cleanup } = props;
  const removable = createMemo(() =>
    cleanup.rows().filter((row) => groupOf(row.folder) !== "stays"),
  );
  const ticked = ({ worktree: { id }, folder }: Row) => {
    const seen = asked()?.get(id);
    return seen?.shown === shownAs(folder) && seen.ticked;
  };
  const chosen = () => removable().filter(ticked);
  const tick = (row: Row, value: boolean) => {
    cleanup.tick(row, value);
    setAsked(
      (all) =>
        all &&
        new Map(all).set(row.worktree.id, {
          shown: shownAs(row.folder),
          ticked: value,
        }),
    );
  };
  const ask = () =>
    setAsked(
      new Map(
        removable().map((row) => [
          row.worktree.id,
          { shown: shownAs(row.folder), ticked: cleanup.ticked(row) },
        ]),
      ),
    );
  // It stays unticked also when it is again as it was.
  createEffect(
    () => {
      const seen = asked();
      return cleanup.rows().flatMap(({ worktree: { id }, folder }) => {
        const was = seen?.get(id);
        return was && was.shown !== shownAs(folder) ? [id] : [];
      });
    },
    (changed) => {
      if (changed.length > 0)
        setAsked(
          (all) =>
            all && new Map([...all].filter(([id]) => !changed.includes(id))),
        );
    },
  );
  // Their rows can be far below the edge of the window. A folder stands in one
  // of the two lines: a removal that was cut off can be finished.
  const cutOff = createMemo(() =>
    cleanup.plan()?.mode === "off"
      ? []
      : cleanup.rows().filter(({ folder }) => folder.partly_removed),
  );
  const left = createMemo(() =>
    cleanup
      .rows()
      .filter((row) => cleanup.refused(row) && !row.folder.partly_removed),
  );
  const line = () => {
    const plan = cleanup.plan();
    if (plan?.mode === "off") return text.off;
    if (plan)
      return removable().length > 0
        ? text.summary(
            removable().length,
            cleanup.rows().length - removable().length,
          )
        : text.nothing;
    return cleanup.checked() !== null && cleanup.total() > 0
      ? text.checking(
          Math.min(cleanup.checked() ?? 0, cleanup.total()),
          cleanup.total(),
        )
      : "\u00a0";
  };
  return (
    <div
      class="wt-cleanup"
      aria-busy={cleanup.checked() !== null ? "true" : undefined}
    >
      <div class="wt-cleanup-line">
        <p
          class="wt-cleanup-summary"
          role="status"
          tabindex="-1"
          ref={(line) => (summary = line)}
        >
          <Show when={cleanup.removing()} fallback={line()}>
            {(run) => text.removing(run().done, run().total)}
          </Show>
        </p>
        <Show
          when={
            cleanup.plan()?.mode !== "off" &&
            removable().length > 0 &&
            asked() === null &&
            cleanup.removing() === null
          }
        >
          <button
            type="button"
            class="quiet"
            disabled={!live(props.core)}
            ref={(button) => (openButton = button)}
            onClick={ask}
          >
            {text.choose}
          </button>
        </Show>
      </div>
      <Show when={live(props.core) && cleanup.failure()}>
        {(failure) => <ErrorMessage error={failure().cause} plain />}
      </Show>
      <Show when={cleanup.outcome()}>
        {(outcome) => (
          <div
            class="wt-cleanup-outcome"
            role="status"
            tabindex="-1"
            // The pressed button is gone. Whoever went elsewhere stays there.
            ref={(line) =>
              queueMicrotask(() => {
                if (document.activeElement === document.body) line.focus();
              })
            }
          >
            <Show when={outcome().removed > 0}>
              <p>
                {text.removed(
                  outcome().removed,
                  outcome().size === null
                    ? null
                    : formatDecimalSize(outcome().size ?? 0, language()),
                )}
              </p>
            </Show>
            <Show when={left().length > 0}>
              <p>{text.kept(left().length)}</p>
              <FolderLinksList
                cleanup={cleanup}
                rows={left()}
                onFolder={props.onFolder}
              />
            </Show>
          </div>
        )}
      </Show>
      <Show when={cutOff().length > 0}>
        <div class="wt-cleanup-cut-off">
          <p>{text.cutOffLine}</p>
          <FolderLinksList
            cleanup={cleanup}
            rows={cutOff()}
            onFolder={props.onFolder}
          />
        </div>
      </Show>
      <Show when={asked() !== null}>
        <div class="core-confirm" role="group" aria-label={text.title}>
          <p
            tabindex="-1"
            ref={(prompt) => queueMicrotask(() => prompt.focus())}
          >
            {text.confirm}
          </p>
          <ul class="wt-cleanup-asked">
            <For each={removable()} keyed={(row) => row.worktree.id}>
              {(row) => (
                <ChoiceRow
                  core={props.core}
                  cleanup={cleanup}
                  row={row()}
                  ticked={ticked(row())}
                  onTick={(value) => tick(row(), value)}
                />
              )}
            </For>
          </ul>
          <button
            type="button"
            disabled={!live(props.core) || chosen().length === 0}
            onClick={() => {
              const picked = chosen();
              setAsked(null);
              void cleanup.remove(picked);
            }}
          >
            {text.remove(chosen().length)}
          </button>
          <button
            type="button"
            class="quiet"
            onClick={() => {
              setAsked(null);
              // Nothing may be left to remove, and then no button is.
              queueMicrotask(() =>
                (openButton?.isConnected && !openButton.disabled
                  ? openButton
                  : summary
                )?.focus(),
              );
            }}
          >
            {words.cancel}
          </button>
        </div>
      </Show>
    </div>
  );
}

function FolderName(props: { cleanup: Cleanup; worktree: Worktree }) {
  return (
    <>
      {props.cleanup.title(props.worktree)}
      <Show when={props.cleanup.mark(props.worktree)}>
        {(mark) => <span class="muted"> {mark()}</span>}
      </Show>
    </>
  );
}

/** Folders by name, each a way to its own row. */
function FolderLinksList(props: {
  cleanup: Cleanup;
  rows: readonly Row[];
  onFolder: (worktree: Worktree) => void;
}) {
  const [all, setAll] = createSignal(false);
  let list: HTMLUListElement | undefined;
  const shown = () => (all() ? props.rows : props.rows.slice(0, LINKED));
  return (
    <ul class="wt-cleanup-links" ref={(links) => (list = links)}>
      <For each={shown()} keyed={(row) => row.worktree.id}>
        {(row) => (
          <li>
            <button
              type="button"
              class="team-link"
              onClick={() => props.onFolder(row().worktree)}
            >
              <FolderName cleanup={props.cleanup} worktree={row().worktree} />
            </button>
          </li>
        )}
      </For>
      <Show when={props.rows.length > shown().length}>
        <li>
          <button
            type="button"
            class="team-link"
            onClick={() => {
              setAll(true);
              // The pressed button is gone: on to the first one that came.
              queueMicrotask(() =>
                list?.querySelectorAll("button").item(LINKED).focus(),
              );
            }}
          >
            {words.table.more(props.rows.length - LINKED)}
          </button>
        </li>
      </Show>
    </ul>
  );
}

function ChoiceRow(props: {
  core: CoreActions;
  cleanup: Cleanup;
  row: Row;
  ticked: boolean;
  onTick: (value: boolean) => void;
}) {
  const whyId = createUniqueId();
  const why = () => props.cleanup.why(props.row);
  return (
    <li class="wt-cleanup-row" data-cleanup={props.row.worktree.id}>
      <label class="wt-cleanup-name">
        <input
          type="checkbox"
          checked={props.ticked}
          disabled={!live(props.core)}
          aria-describedby={whyId}
          onChange={(event) => props.onTick(event.currentTarget.checked)}
        />
        <span translate="no">
          <FolderName cleanup={props.cleanup} worktree={props.row.worktree} />
        </span>
      </label>
      <div class="wt-cleanup-why" id={whyId}>
        <For
          each={
            why().length > 0
              ? why()
              : [text.readyNote(props.row.folder.task_ids.length)]
          }
        >
          {(line) => <p>{line}</p>}
        </For>
      </div>
    </li>
  );
}

/** «Закончить удаление» in the row of a folder whose removal was cut off. */
export function FinishRemoval(props: {
  core: CoreActions;
  cleanup: Cleanup;
  row: Row;
}) {
  return (
    <Show when={props.row.folder.partly_removed}>
      <button
        type="button"
        class="quiet"
        disabled={
          !live(props.core) ||
          props.cleanup.removing() !== null ||
          props.row.folder.holds === "all"
        }
        onClick={() => void props.cleanup.remove([props.row])}
      >
        {text.finish}
      </button>
    </Show>
  );
}

/** Under the folders, folded: what was removed, and who looks by itself. */
export function CleanupHistory(props: {
  core: CoreActions;
  projectId: string;
  cleanup: Cleanup;
  listed: number;
}) {
  const version = () =>
    [
      props.listed,
      props.cleanup.runs(),
      // A folder that it could not remove stays in the list above.
      props.core.cleanupPass(props.projectId)?.at,
      ...(props.core.worktrees(props.projectId) ?? []).map((item) => item.id),
    ].join();
  return (
    <History
      core={props.core}
      projectId={props.projectId}
      names={props.cleanup.names}
      version={version()}
      lastCheck={props.cleanup.plan()?.lastCheck ?? null}
    />
  );
}
