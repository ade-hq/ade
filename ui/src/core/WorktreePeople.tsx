// ADE-486: under a folder in «Worktree», who is in it now or who worked in
// it last, and its tasks, each with the way there (worktree-people.ts).
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
  type Accessor,
} from "solid-js";
import type { CoreActions, Worktree } from "../data/projects-source";
import type {
  Common_Holder,
  Common_Terminal,
  Common_Worktree,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import type { Task } from "../team/team-source";
import { terminalName } from "../terminal/agents";
import { useControlActions } from "./ApprovalRows";
import { rosterTone } from "./CoreRoster";
import { roleStateLabel } from "./RoleTabHeader";
import { probe, timed } from "../ade-1238";
import {
  byFolder,
  folderLast,
  folderNow,
  folderTasks,
} from "./worktree-people";

const text = strings.core.worktrees.people;

/** Tasks shown before «Ещё N». */
const TASKS_SHOWN = 3;

/** The project's tasks: read, refused, or not known (yet). */
export type FolderTaskRead = readonly Task[] | "failed" | null;

export interface FolderLinks {
  terminal(id: string): void;
  task(key: string): void;
  /** To the folder's own row, which it opens. */
  folder(worktree: Worktree): void;
}

/** What the project's folders share: one reading for all of their rows. */
export function createFolderPeople(
  core: CoreActions,
  projectId: Accessor<string>,
  open: Accessor<boolean>,
  tasks: Accessor<FolderTaskRead>,
) {
  const [holders, setHolders] = createSignal<
    ReadonlyMap<string, readonly Common_Holder[]>
  >(new Map());
  const [ended, setEnded] = createSignal<{
    terminals: readonly Common_Terminal[];
    failed: boolean;
  }>({ terminals: [], failed: false });
  const terminals = createMemo(() => core.terminals(projectId()));
  const openIds = createMemo(() =>
    terminals()
      .map((item) => item.id)
      .join(),
  );
  // A tab that closes joins the closed ones, so they are read again then.
  let asked = 0;
  createEffect(
    () => {
      const client = open() ? core.terminalClient() : undefined;
      return client
        ? { client, project_id: projectId(), ids: openIds() }
        : null;
    },
    (source) => {
      const turn = ++asked;
      if (!source) return;
      source.client
        .request("terminal.list", {
          project_id: source.project_id,
          include_closed: true,
        })
        .then(
          (result) => {
            if (turn !== asked) return;
            setEnded({
              terminals: result.terminals.filter(
                (item) => item.worktree_id && item.agent,
              ),
              failed: false,
            });
          },
          () => {
            // A lost connection is not a refusal: the next one reads again.
            if (turn === asked && core.terminalClient() === source.client)
              setEnded({ terminals: [], failed: true });
          },
        );
    },
  );
  const present = createMemo(() => byFolder(terminals()));
  const closed = createMemo(() => {
    const tabs = new Set(terminals().map((item) => item.id));
    return byFolder(ended().terminals.filter((item) => !tabs.has(item.id)));
  });
  // ADE-1238, the measurement branch only: what was said of a folder last.
  const nows = new Map<string, ReturnType<typeof folderNow>>();
  const sameItems = (a: readonly unknown[], b: readonly unknown[]) =>
    a.length === b.length && a.every((item, index) => item === b[index]);
  const keptNow = (id: string, next: ReturnType<typeof folderNow>) => {
    if (!probe.stableNow) return next;
    const was = nows.get(id);
    if (
      nows.has(id) &&
      (was === next ||
        (was &&
          next &&
          was.unconfirmed === next.unconfirmed &&
          sameItems(was.terminals, next.terminals) &&
          sameItems(was.elsewhere, next.elsewhere)))
    )
      return was ?? null;
    nows.set(id, next);
    return next;
  };
  const taskMap = createMemo(() => {
    const read = tasks();
    return read === null || read === "failed"
      ? read
      : folderTasks(read as readonly Task[]);
  });
  return {
    /** Tasks by folder, or why there are none to show. */
    tasks: taskMap,
    /** The holders of a fresh Git listing. */
    listed(worktrees: readonly Common_Worktree[]) {
      setHolders(new Map(worktrees.map((item) => [item.id, item.holders])));
    },
    now: (id: string) =>
      timed("people", () =>
        keptNow(
          id,
          folderNow(
            core.terminalClient() !== undefined,
            present().get(id) ?? [],
            holders().get(id) ?? [],
            (terminalId) => {
              const found = core.terminal(terminalId);
              return found?.project_id === projectId() ? undefined : found;
            },
          ),
        ),
      ),
    last: (id: string) =>
      folderLast(present().get(id) ?? [], closed().get(id) ?? []),
    lastFailed: () => ended().failed,
  };
}

export type FolderPeople = ReturnType<typeof createFolderPeople>;

function TerminalLink(props: { id: string; name: string; links: FolderLinks }) {
  return (
    <button
      type="button"
      class="team-link"
      aria-label={strings.terminal.single.openTerminal(props.name)}
      onClick={() => props.links.terminal(props.id)}
    >
      {props.name}
    </button>
  );
}

function NowLine(props: {
  terminals: readonly Common_Terminal[];
  elsewhere: readonly Common_Terminal[];
  links: FolderLinks;
}) {
  const labelId = createUniqueId();
  const actions = useControlActions();
  const recovery = (item: Common_Terminal) =>
    item.agent && actions()?.recovery(item.agent.role_id);
  return (
    <div class="wt-line">
      <span id={labelId} class="wt-label">
        {text.now}
      </span>
      <ul class="wt-values" aria-labelledby={labelId}>
        <For each={props.terminals} keyed={(item) => item.id}>
          {(item) => (
            <li class="wt-value" data-terminal-row={item().id}>
              <TerminalLink
                id={item().id}
                name={terminalName(item())}
                links={props.links}
              />
              <Show
                when={item().agent}
                fallback={
                  <span class="muted">{strings.terminal.standalone}</span>
                }
              >
                <span
                  class="agent-state"
                  data-tone={rosterTone(item(), recovery(item()))}
                >
                  <span class="state-dot" aria-hidden="true" />
                  <span>{roleStateLabel(item(), recovery(item()))}</span>
                </span>
              </Show>
            </li>
          )}
        </For>
        <For each={props.elsewhere} keyed={(item) => item.id}>
          {(item) => (
            <li class="wt-value">
              <span class="wt-text">
                {text.elsewhere(terminalName(item()))}
              </span>
            </li>
          )}
        </For>
      </ul>
    </div>
  );
}

function TasksLine(props: { tasks: readonly Task[]; links: FolderLinks }) {
  const labelId = createUniqueId();
  const [all, setAll] = createSignal(false);
  let list: HTMLUListElement | undefined;
  const shown = () => (all() ? props.tasks : props.tasks.slice(0, TASKS_SHOWN));
  const showAll = () => {
    setAll(true);
    // The pressed button is gone: the first task it brought has the focus.
    onSettled(() =>
      list
        ?.querySelectorAll<HTMLButtonElement>(".team-link")
        [TASKS_SHOWN]?.focus(),
    );
  };
  return (
    <div class="wt-line">
      <span id={labelId} class="wt-label">
        {text.task}
      </span>
      <ul
        class="wt-values"
        aria-labelledby={labelId}
        ref={(element) => (list = element)}
      >
        <For each={shown()} keyed={(task) => task.id}>
          {(task) => (
            <li class="wt-value">
              <button
                type="button"
                class="team-link"
                onClick={() => props.links.task(task().id)}
              >
                <span class="task-id" translate="no">
                  {task().id}
                </span>{" "}
                {task().title}
              </button>
            </li>
          )}
        </For>
        <Show when={props.tasks.length > shown().length}>
          <li class="wt-value">
            <button type="button" class="quiet wt-more" onClick={showAll}>
              {text.more(props.tasks.length - TASKS_SHOWN)}
            </button>
          </li>
        </Show>
      </ul>
    </div>
  );
}

export function WorktreePeople(props: {
  worktree: Worktree;
  people: FolderPeople;
  links: FolderLinks;
}) {
  const now = createMemo(() => props.people.now(props.worktree.id));
  const empty = () => {
    const found = now();
    return (
      found !== null &&
      found.terminals.length === 0 &&
      found.elsewhere.length === 0
    );
  };
  const last = createMemo(() =>
    empty() && !props.people.lastFailed()
      ? props.people.last(props.worktree.id)
      : null,
  );
  const tasks = () => {
    const read = props.people.tasks();
    return read && read !== "failed"
      ? (read.get(props.worktree.id) ?? [])
      : null;
  };
  return (
    <div class="wt-people">
      <Show when={now()} fallback={<p class="muted">{text.offline}</p>}>
        {(found) => (
          <>
            <Show when={!empty()} fallback={<p class="muted">{text.nobody}</p>}>
              <NowLine
                terminals={found().terminals}
                elsewhere={found().elsewhere}
                links={props.links}
              />
            </Show>
            <Show when={found().unconfirmed}>
              <p class="wt-unconfirmed">{text.unconfirmed}</p>
            </Show>
          </>
        )}
      </Show>
      <Show when={last()}>
        {(found) => (
          <div class="wt-line">
            <span class="wt-label">{text.last}</span>
            <span class="wt-values wt-value">
              <span class="wt-text">
                <Show when={found().terminalId} fallback={found().title}>
                  {(id) => (
                    <TerminalLink
                      id={id()}
                      name={found().title}
                      links={props.links}
                    />
                  )}
                </Show>
                {`, ${strings.team.at(found().at)}`}
              </span>
            </span>
          </div>
        )}
      </Show>
      <Show when={empty() && props.people.lastFailed()}>
        <p class="muted">{text.lastFailed}</p>
      </Show>
      <Show when={tasks()}>
        {(found) => (
          <Show
            when={found().length > 0}
            fallback={
              <Show when={props.worktree.location !== "main"}>
                <p class="muted">{text.noTask}</p>
              </Show>
            }
          >
            <TasksLine tasks={found()} links={props.links} />
          </Show>
        )}
      </Show>
      <Show when={props.people.tasks() === "failed"}>
        <p class="muted">{text.tasksFailed}</p>
      </Show>
    </div>
  );
}
