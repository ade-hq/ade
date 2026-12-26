// ADE-545: above the folders of «Worktree», which finished tasks' folders can
// go and why the others stay, with the removals of the last 30 days, and in a
// folder's own row the person's pin (worktree-cleanup.ts).
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
} from "solid-js";
import type { CoreActions, Worktree } from "../data/projects-source";
import { folderName, lastSegment } from "../format";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Worktrees_CleanupLogEntry } from "../ipc/wire.generated";
import { createChangeEffect } from "../on-change";
import { ChevronDown } from "../shell/icons";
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
  type Choice,
  type CleanupFolder,
  type CleanupGroup,
  type CleanupNames,
  type CleanupPlan,
} from "./worktree-cleanup";
import "./worktree-cleanup.css";

const words = strings.core.worktrees;
const text = words.cleanup;

/** The most that `worktree.cleanup.log` answers at once. */
const LOG_LIMIT = 100;

/** ADE-610: with more folders than this the list of those that stay is folded. */
const SHOWN_WHOLE = 10;

const live = (core: CoreActions) => core.terminalClient() !== undefined;

/** Whether the core has the cleanup; without a connection, whether it had. */
const createOffer = (core: CoreActions) =>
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

interface Row {
  worktree: Worktree;
  folder: CleanupFolder;
}

interface Outcome {
  removed: number;
  size: number | null;
  kept: number;
}

/** What the page has read of the project's folders, and the removals. */
function createCleanup(props: CleanupProps) {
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

  async function read(client: CoreClient, ids: readonly string[] | null) {
    if (!ids) setChecked(0);
    try {
      const found = await readPlan(client, props.projectId, ids, (count) => {
        if (!ids) setChecked(count);
      });
      const all = new Map(ids ? plan()?.folders : []);
      for (const id of ids ?? []) all.delete(id);
      for (const [id, folder] of found.folders) all.set(id, folder);
      if ([...all.values()].some((item) => item.reason === "will_resume")) {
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
      setPlan({ ...found, folders: all });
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
    setRefused(left);
    if (operations.length > 0 || left.size > 0)
      setOutcome({ removed: operations.length, size, kept: left.size });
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
    /**
     * Its removal did not succeed: the last one from this page, or one that
     * was cut off, of which the page may have had no answer.
     */
    unfinished: ({ worktree: { id }, folder }: Row) =>
      refused().has(id) || folder.partly_removed,
    remove,
    removing,
    outcome,
    runs,
    names,
  };
}

type Cleanup = ReturnType<typeof createCleanup>;

interface CleanupProps {
  core: CoreActions;
  projectId: string;
  /** How many times Git was read since the tab is on the page. */
  listed: number;
  tasks: FolderTaskRead;
}

function FolderRow(props: {
  cleanup: Cleanup;
  row: Row;
  /** Nothing can start now. */
  still: boolean;
}) {
  const whyId = createUniqueId();
  const name = () => folderName(props.row.worktree);
  const why = () => props.cleanup.why(props.row);
  return (
    <li class="wt-cleanup-row" data-cleanup={props.row.worktree.id}>
      <Show
        when={props.row.folder.holds !== "all"}
        fallback={
          <span class="wt-cleanup-name" translate="no">
            {name()}
          </span>
        }
      >
        <label class="wt-cleanup-name">
          <input
            type="checkbox"
            checked={props.cleanup.ticked(props.row)}
            disabled={props.still}
            aria-describedby={why().length > 0 ? whyId : undefined}
            onChange={(event) =>
              props.cleanup.tick(props.row, event.currentTarget.checked)
            }
          />
          <span translate="no">{name()}</span>
        </label>
      </Show>
      <div class="wt-cleanup-why">
        <div id={whyId}>
          <For each={why()}>{(line) => <p>{line}</p>}</For>
        </div>
        <Show when={props.row.folder.partly_removed}>
          <button
            type="button"
            class="quiet"
            aria-label={`${text.finish}: ${name()}`}
            aria-describedby={whyId}
            disabled={props.still || props.row.folder.holds === "all"}
            onClick={() => void props.cleanup.remove([props.row])}
          >
            {text.finish}
          </button>
        </Show>
      </div>
    </li>
  );
}

function FolderRows(props: {
  cleanup: Cleanup;
  rows: readonly Row[];
  still: boolean;
}) {
  return (
    <ul>
      <For each={props.rows} keyed={(row) => row.worktree.id}>
        {(row) => (
          <FolderRow cleanup={props.cleanup} row={row()} still={props.still} />
        )}
      </For>
    </ul>
  );
}

function FolderGroup(props: {
  cleanup: Cleanup;
  title: string;
  /** What is true of every folder here that has no words of its own. */
  note?: string;
  group: CleanupGroup;
  still: boolean;
  /** A long list starts folded, with the number in its heading. */
  folds?: boolean;
}) {
  const titleId = createUniqueId();
  const panelId = createUniqueId();
  // The person's own choice: no new reading of the folders touches it.
  const [open, setOpen] = createSignal(false);
  const rows = createMemo(() =>
    props.cleanup.rows().filter((row) => groupOf(row.folder) === props.group),
  );
  // The core offers a removal that was cut off without asking again for its
  // task or the main branch, and a refused folder may have changed. Both have
  // words of their own and stand above the note.
  const noted = createMemo(() =>
    props.note
      ? rows().filter((row) => props.cleanup.why(row).length === 0)
      : [],
  );
  const others = createMemo(() =>
    rows().filter((row) => !noted().includes(row)),
  );
  const long = () => props.folds === true && rows().length > SHOWN_WHOLE;
  // What a removal left stands above the fold, open or not.
  const foldable = (row: Row) => long() && !props.cleanup.unfinished(row);
  const shown = createMemo(() => others().filter((row) => !foldable(row)));
  const folded = createMemo(() => others().filter(foldable));
  return (
    <Show when={rows().length > 0}>
      <section
        class="wt-cleanup-group"
        aria-labelledby={titleId}
        data-group={props.group}
      >
        <Show when={long()} fallback={<h5 id={titleId}>{props.title}</h5>}>
          <h5 id={titleId} class="row-heading">
            <button
              type="button"
              class="row-toggle"
              aria-expanded={open() ? "true" : "false"}
              aria-controls={panelId}
              onClick={() => setOpen(!open())}
            >
              <span>{props.title}</span>{" "}
              <span class="count">{strings.number(rows().length)}</span>
              <span class="chevron" aria-hidden="true">
                <ChevronDown />
              </span>
            </button>
          </h5>
        </Show>
        <Show when={shown().length > 0}>
          <FolderRows
            cleanup={props.cleanup}
            rows={shown()}
            still={props.still}
          />
        </Show>
        <Show when={long()}>
          <div id={panelId} hidden={!open()}>
            <Show when={open()}>
              <FolderRows
                cleanup={props.cleanup}
                rows={folded()}
                still={props.still}
              />
            </Show>
          </div>
        </Show>
        <Show when={noted().length > 0}>
          <p class="wt-cleanup-note">{props.note}</p>
          <FolderRows
            cleanup={props.cleanup}
            rows={noted()}
            still={props.still}
          />
        </Show>
      </section>
    </Show>
  );
}

function History(props: {
  core: CoreActions;
  projectId: string;
  names: CleanupNames;
  /** Changes when there may be a new removal. */
  version: string;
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

function CleanupBlock(props: CleanupProps) {
  const cleanup = createCleanup(props);
  const titleId = createUniqueId();
  const [asking, setAsking] = createSignal<readonly Row[] | null>(null);
  let removeButton: HTMLButtonElement | undefined;
  const chosen = () => cleanup.rows().filter(cleanup.ticked);
  const removable = () =>
    cleanup.rows().filter((row) => groupOf(row.folder) !== "stays").length;
  const still = () =>
    cleanup.removing() !== null || asking() !== null || !live(props.core);
  const version = () =>
    [
      props.listed,
      cleanup.runs(),
      // A folder that it could not remove stays in the list below.
      props.core.cleanupPass(props.projectId)?.at,
      ...(props.core.worktrees(props.projectId) ?? []).map((item) => item.id),
    ].join();
  return (
    <section
      class="wt-cleanup"
      aria-labelledby={titleId}
      aria-busy={cleanup.checked() !== null ? "true" : undefined}
    >
      <h4 id={titleId}>{text.title}</h4>
      <Show
        when={cleanup.plan()?.mode !== "off"}
        fallback={<p class="muted">{text.off}</p>}
      >
        <Show
          when={
            cleanup.plan() === null &&
            cleanup.checked() !== null &&
            cleanup.total() > 0
          }
        >
          <p class="muted" role="status">
            {text.checking(
              Math.min(cleanup.checked() ?? 0, cleanup.total()),
              cleanup.total(),
            )}
          </p>
        </Show>
        <Show when={live(props.core) && cleanup.failure()}>
          {(failure) => <ErrorMessage error={failure().cause} plain />}
        </Show>
        <Show when={cleanup.plan()}>
          <p class="wt-cleanup-summary">
            {removable() > 0
              ? text.summary(removable(), cleanup.rows().length - removable())
              : text.nothing}
          </p>
          <Show when={cleanup.plan()?.lastCheck}>
            {(time) => <p class="muted">{text.lastCheck(time())}</p>}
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
                <Show when={outcome().kept > 0}>
                  <p>{text.kept(outcome().kept)}</p>
                </Show>
              </div>
            )}
          </Show>
          <FolderGroup
            cleanup={cleanup}
            title={text.ready}
            note={text.readyNote}
            group="ready"
            still={still()}
          />
          <FolderGroup
            cleanup={cleanup}
            title={text.byHand}
            group="byHand"
            still={still()}
          />
          <Show when={cleanup.removing()}>
            {(run) => (
              <p role="status">{text.removing(run().done, run().total)}</p>
            )}
          </Show>
          <Show when={asking()}>
            {(rows) => (
              <div class="core-confirm" role="group" aria-label={text.title}>
                <p
                  tabindex="-1"
                  ref={(prompt) => queueMicrotask(() => prompt.focus())}
                >
                  {text.confirm}
                </p>
                <ul class="wt-cleanup-asked" translate="no">
                  <For each={rows()}>
                    {(row) => <li>{folderName(row.worktree)}</li>}
                  </For>
                </ul>
                <button
                  type="button"
                  disabled={!live(props.core)}
                  onClick={() => {
                    const picked = rows();
                    setAsking(null);
                    void cleanup.remove(picked);
                  }}
                >
                  {words.confirmRemove}
                </button>
                <button
                  type="button"
                  class="quiet"
                  onClick={() => {
                    setAsking(null);
                    queueMicrotask(() => removeButton?.focus());
                  }}
                >
                  {words.cancel}
                </button>
              </div>
            )}
          </Show>
          <Show
            when={
              removable() > 0 &&
              asking() === null &&
              cleanup.removing() === null
            }
          >
            <button
              type="button"
              class="quiet wt-cleanup-remove"
              disabled={still() || chosen().length === 0}
              ref={(button) => (removeButton = button)}
              onClick={() => setAsking(chosen())}
            >
              {text.remove(chosen().length)}
            </button>
          </Show>
          <FolderGroup
            cleanup={cleanup}
            title={text.stays}
            group="stays"
            still={still()}
            folds
          />
        </Show>
      </Show>
      <History
        core={props.core}
        projectId={props.projectId}
        names={cleanup.names}
        version={version()}
      />
    </section>
  );
}

/** Nothing where the core has no cleanup. */
export function WorktreeCleanup(props: CleanupProps) {
  const offered = createOffer(props.core);
  return (
    <Show when={offered()}>
      <CleanupBlock
        core={props.core}
        projectId={props.projectId}
        listed={props.listed}
        tasks={props.tasks}
      />
    </Show>
  );
}
