import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
} from "solid-js";
import { Dropdown } from "../shell/Dropdown";
import { MoreMenu } from "../shell/MoreMenu";
import { strings } from "../strings";
import {
  assigneeKey,
  assigneeName,
  boardAssignees,
  boardError,
  boardOrder,
  boardStatus,
  columns,
  safePullRequest,
  type Assignee,
  type BoardStatus,
} from "./board";
import { AgentsIcon } from "./icons";
import { Badge, holderProblem, stepPosition, taskTone } from "./parts";
import type { TeamSession } from "./session";
import { outcomeLabel } from "./TaskParts";
import type { Task } from "./team-source";

const text = strings.team.board;

export interface BoardFilters {
  query: string;
  assignee: string;
  label: string;
  view: "board" | "people" | "archived";
}

const noAssignee = "unassigned";
const pageSize = 50;

export type BoardLimits = Partial<Record<BoardStatus, number>>;

function revealLimit(items: readonly Task[], matches: (task: Task) => boolean) {
  return Math.ceil((items.findIndex(matches) + 1) / pageSize) * pageSize;
}

export function AssigneeAvatars(props: {
  session: TeamSession;
  assignees: readonly Assignee[];
}) {
  const visible = () => props.assignees.slice(0, 3);
  const names = () =>
    props.assignees.map((person) => assigneeName(props.session, person));
  return (
    <Show when={props.assignees.length}>
      <span
        class="board-avatars"
        role="img"
        aria-label={names().join(", ")}
        title={names().join(", ")}
      >
        <For each={visible()}>
          {(person) => (
            <AssigneeAvatar session={props.session} person={person} />
          )}
        </For>
        <Show when={props.assignees.length > 3}>
          <span class="board-avatar board-avatar-more" aria-hidden="true">
            +{strings.number(props.assignees.length - 3)}
          </span>
        </Show>
      </span>
    </Show>
  );
}

export function AssigneeAvatar(props: {
  session: TeamSession;
  person: Assignee;
}) {
  const name = () => assigneeName(props.session, props.person);
  const initials = () =>
    name()
      .trim()
      .split(/\s+/u)
      .slice(0, 2)
      .map((part) => [...part][0])
      .join("")
      .toLocaleUpperCase(strings.locale);
  return (
    <span class="board-avatar" aria-hidden="true" title={name()}>
      {props.person.kind === "role" ? <AgentsIcon /> : initials()}
    </span>
  );
}

interface Move {
  status: BoardStatus;
  before: string | null;
}

function TaskCard(props: {
  session: TeamSession;
  task: Task;
  opener: string;
  childrenTasks: readonly Task[];
  canMove: boolean;
  busy: boolean;
  lane?: readonly Task[];
  onDrag: (id: string | null) => void;
  onMove: (task: Task, move: Move) => void;
  onOpen: (taskId: string, opener: string) => void;
}) {
  const titleId = createUniqueId();
  const detailsId = createUniqueId();
  const status = () =>
    props.task.status === "closed" && props.task.outcome
      ? outcomeLabel(props.task.outcome, props.task.close?.supersededBy ?? null)
      : props.task.status === "working"
        ? text.agentWorking
        : strings.team.taskStatus[props.task.status];
  const pr = () => safePullRequest(props.task.board?.pull_request_url);
  const problem = () => holderProblem(props.session, props.task);
  const done = () =>
    props.childrenTasks.filter((task) => boardStatus(task) === "done").length;
  const index = () =>
    props.lane?.findIndex((task) => task.id === props.task.id) ?? -1;
  const canMoveLater = () =>
    index() >= 0 && index() < (props.lane?.length ?? 0) - 1;
  const round = () => props.task.rounds?.used ?? props.task.review?.round ?? 0;
  const move = (status: BoardStatus, before: string | null) =>
    props.onMove(props.task, { status, before });

  return (
    <li
      class="board-card"
      data-board-card={props.task.id}
      data-status={props.task.status}
      draggable={props.canMove && !props.busy ? "true" : "false"}
      onDragStart={(event) => {
        if (!props.canMove || props.busy || !event.dataTransfer) {
          event.preventDefault();
          return;
        }
        event.dataTransfer.effectAllowed = "move";
        event.dataTransfer.setData("text/plain", props.task.id);
        props.onDrag(props.task.id);
      }}
      onDragEnd={() => props.onDrag(null)}
    >
      <div class="board-card-head">
        <button
          type="button"
          class="board-card-title"
          data-opener={props.opener}
          aria-labelledby={titleId}
          aria-describedby={detailsId}
          title={`${props.task.id} ${props.task.title}`}
          onClick={() => props.onOpen(props.task.id, props.opener)}
        >
          <span id={titleId} class="board-card-name">
            <span class="task-id" translate="no">
              {props.task.id}
            </span>{" "}
            <span>{props.task.title}</span>
          </span>
        </button>
        <Show when={props.canMove}>
          <MoreMenu
            class="board-move"
            label={text.moveTask(props.task.id)}
            toggleRef={(button) => (button.dataset.boardMove = props.task.id)}
          >
            <For
              each={columns.filter(
                (column) => column !== boardStatus(props.task),
              )}
            >
              {(column) => (
                <button
                  type="button"
                  disabled={props.busy}
                  onClick={() => move(column, null)}
                >
                  {text.columns[column]}
                </button>
              )}
            </For>
            <button
              type="button"
              disabled={props.busy || index() <= 0}
              onClick={() =>
                move(
                  boardStatus(props.task),
                  props.lane?.[index() - 1]?.recordId ?? null,
                )
              }
            >
              {text.moveEarlier}
            </button>
            <button
              type="button"
              disabled={props.busy || !canMoveLater()}
              onClick={() =>
                move(
                  boardStatus(props.task),
                  props.lane?.[index() + 2]?.recordId ?? null,
                )
              }
            >
              {text.moveLater}
            </button>
          </MoreMenu>
        </Show>
      </div>
      <div class="board-card-state" id={detailsId}>
        <Show
          when={
            props.task.holder ||
            !props.task.recordId ||
            props.task.status !== "waiting"
          }
        >
          <div class="board-chips">
            <Show
              when={problem()}
              fallback={
                <Badge tone={taskTone[props.task.status]}>{status()}</Badge>
              }
            >
              {(label) => <Badge tone="danger">{label()}</Badge>}
            </Show>
          </div>
        </Show>
        <Show when={props.task.holder}>
          {(holder) => (
            <span class="board-meta">
              {strings.team.tasks.holder(props.session.partyName(holder()))}
            </span>
          )}
        </Show>
        <Show when={round() > 0}>
          <span class="board-meta">{strings.team.tasks.round(round())}</span>
        </Show>
        <span class="team-sr-only">{stepPosition(props.task)}</span>
      </div>
      <Show when={props.task.board?.labels.length}>
        <div class="board-chips">
          <For each={props.task.board?.labels ?? []}>
            {(label) => <Badge tone="muted">{label}</Badge>}
          </For>
        </div>
      </Show>
      <Show
        when={
          props.task.branch ||
          pr() ||
          (props.task.ci && props.task.ci !== "none")
        }
      >
        <div class="board-evidence">
          <Show when={props.task.branch}>
            {(branch) => (
              <span class="board-branch mono" title={branch()} translate="no">
                {branch()}
              </span>
            )}
          </Show>
          <Show when={pr()}>
            {(link) => (
              <a
                href={link()}
                target="_blank"
                rel="noreferrer"
                class="team-link"
              >
                {text.pr}
              </a>
            )}
          </Show>
          <Show
            when={props.task.ci && props.task.ci !== "none" && props.task.ci}
          >
            {(ci) => <span data-ci={ci()}>{text.checks[ci()]}</span>}
          </Show>
        </div>
      </Show>
      <Show
        when={(props.task.commentCount ?? 0) > 0 || props.childrenTasks.length}
      >
        <div class="board-meta board-metrics">
          <Show when={props.childrenTasks.length}>
            {text.subtasksCount(done(), props.childrenTasks.length)}
          </Show>
          <Show when={props.task.commentCount || undefined}>
            {(count) => <span>{text.commentsCount(count())}</span>}
          </Show>
        </div>
      </Show>
      <AssigneeAvatars
        session={props.session}
        assignees={props.task.board?.assignees ?? []}
      />
    </li>
  );
}

export function TaskBoard(props: {
  single: boolean;
  session: TeamSession;
  filters: BoardFilters;
  limits: BoardLimits;
  opener: string | null;
  onLimit: (column: BoardStatus, limit: number) => void;
  onFilter: (patch: Partial<BoardFilters>) => void;
  onOpenTask: (taskId: string, opener: string) => void;
  onCreate: (opener: string) => void;
}) {
  const titleId = createUniqueId();
  const [dragged, setDragged] = createSignal<string | null>(null);
  const [drop, setDrop] = createSignal<BoardStatus | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [notice, setNotice] = createSignal("");
  let root: HTMLElement | undefined;
  let mounted = true;
  onCleanup(() => {
    mounted = false;
  });
  const writable = () =>
    Boolean(props.session.board && props.session.team.ready);
  const tasks = () => props.session.team.tasks;
  const active = createMemo(() =>
    tasks().filter((task) => !task.board?.archived_at),
  );
  const archived = createMemo(() =>
    tasks().filter((task) => task.board?.archived_at),
  );
  const shown = () =>
    props.filters.view === "archived" ? archived() : active();
  const assignees = createMemo(() => boardAssignees(shown()));
  const labels = createMemo(() =>
    [...new Set(shown().flatMap((task) => task.board?.labels ?? []))].sort(
      (a, b) => a.localeCompare(b, strings.locale),
    ),
  );
  const children = createMemo(() => {
    const byParent = new Map<string, Task[]>();
    for (const task of tasks()) {
      if (!task.parentId) continue;
      const list = byParent.get(task.parentId);
      if (list) list.push(task);
      else byParent.set(task.parentId, [task]);
    }
    return byParent;
  });
  const columnItems = (column: BoardStatus) =>
    visible().filter((task) => boardStatus(task) === column);
  const visible = createMemo(() => {
    const { assignee, label, query } = props.filters;
    const term = query.trim().toLocaleLowerCase(strings.locale);
    return shown()
      .filter((task) => {
        const people = task.board?.assignees ?? [];
        return (
          (!term ||
            `${task.id} ${task.title}`
              .toLocaleLowerCase(strings.locale)
              .includes(term)) &&
          (!label || task.board?.labels.includes(label)) &&
          (!assignee ||
            (assignee === noAssignee
              ? people.length === 0
              : people.some((person) => assigneeKey(person) === assignee)))
        );
      })
      .sort(boardOrder);
  });
  const lanes = createMemo(() => ({
    backlog: active()
      .filter((task) => boardStatus(task) === "backlog")
      .sort(boardOrder),
    todo: active()
      .filter((task) => boardStatus(task) === "todo")
      .sort(boardOrder),
    in_progress: active()
      .filter((task) => boardStatus(task) === "in_progress")
      .sort(boardOrder),
    done: active()
      .filter((task) => boardStatus(task) === "done")
      .sort(boardOrder),
  }));
  const groups = createMemo(() => {
    const memberships = new Map<string, { label: string; tasks: Task[] }>();
    for (const task of visible()) {
      const people = task.board?.assignees ?? [];
      for (const person of people.length ? people : [null]) {
        const key = person ? assigneeKey(person) : noAssignee;
        const group = memberships.get(key);
        if (group) group.tasks.push(task);
        else
          memberships.set(key, {
            label: person
              ? assigneeName(props.session, person)
              : text.unassigned,
            tasks: [task],
          });
      }
    }
    return [...memberships.entries()].sort(([, a], [, b]) =>
      a.label.localeCompare(b.label, strings.locale),
    );
  });

  const onDrag = (id: string | null) => {
    setDragged(id);
    if (!id) setDrop(null);
  };
  const move = async (task: Task, target: Move, restoreFocus: boolean) => {
    const actions = props.session.board;
    if (!actions || !writable() || busy()) return;
    const moveSelector = `[data-board-move="${CSS.escape(task.id)}"]`;
    const source = restoreFocus
      ? root?.querySelector(moveSelector)?.closest("[data-board-card]")
      : undefined;
    const focused = document.activeElement;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await actions.update(task.id, {
        board: { status: target.status },
        board_before_id: target.before,
      });
      setNotice(text.moved);
    } catch (error) {
      setError(boardError(error));
    } finally {
      setBusy(false);
      if (restoreFocus && mounted) {
        onSettled(() => {
          requestAnimationFrame(() => {
            if (!mounted) return;
            const current = props.session.task(task.id);
            if (current) {
              const column = boardStatus(current);
              const limit = revealLimit(
                columnItems(column),
                (item) => item.id === task.id,
              );
              if (limit > (props.limits[column] ?? pageSize))
                props.onLimit(column, limit);
            }
            onSettled(() => {
              const currentFocus = document.activeElement;
              if (
                !mounted ||
                (currentFocus !== document.body &&
                  (currentFocus !== focused || !source?.contains(currentFocus)))
              )
                return;
              const control = root?.querySelector<HTMLElement>(moveSelector);
              (
                control ?? root?.querySelector<HTMLElement>("[data-view-title]")
              )?.focus();
            });
          });
        });
      }
    }
  };
  const cards = (
    items: () => readonly Task[],
    group: string,
    lane?: () => readonly Task[],
  ) => (
    <For each={items()}>
      {(task) => (
        <TaskCard
          session={props.session}
          task={task}
          opener={
            group && group !== "archive"
              ? `board:${task.id}:${group}`
              : `board:${task.id}`
          }
          childrenTasks={children().get(task.recordId ?? "") ?? []}
          canMove={Boolean(lane && writable() && task.recordId)}
          busy={busy()}
          lane={lane?.()}
          onDrag={onDrag}
          onMove={(task, target) => void move(task, target, true)}
          onOpen={props.onOpenTask}
        />
      )}
    </For>
  );
  const hasTasks = () => active().length > 0 || archived().length > 0;

  return (
    <section
      class="team-section built-in-board"
      aria-labelledby={titleId}
      ref={(element) => (root = element)}
    >
      <div class="team-section-head board-heading">
        <h3 id={titleId} tabindex="-1" data-view-title>
          {strings.team.tasks.title}
        </h3>
        <span class="count">{strings.number(shown().length)}</span>
        <Show when={hasTasks() && props.session.board}>
          <button
            type="button"
            class="quiet board-new"
            data-opener="board:new"
            onClick={() => props.onCreate("board:new")}
          >
            {text.newTask}
          </button>
        </Show>
      </div>
      <Show
        when={hasTasks()}
        fallback={
          <div class="region-empty board-empty">
            <p>{props.single ? text.empty : strings.team.tasks.empty}</p>
            <Show when={props.session.board}>
              <button
                type="button"
                class="quiet"
                data-opener="board:new"
                onClick={() => props.onCreate("board:new")}
              >
                {text.newTask}
              </button>
            </Show>
          </div>
        }
      >
        <div class="board-toolbar">
          <div class="board-views">
            <For each={["board", "people", "archived"] as const}>
              {(view) => (
                <button
                  type="button"
                  class="project-tab"
                  aria-pressed={props.filters.view === view ? "true" : "false"}
                  onClick={() =>
                    props.onFilter({ view, label: "", assignee: "" })
                  }
                >
                  {view === "people" ? text.who : text[view]}
                </button>
              )}
            </For>
          </div>
          <div class="board-filters">
            <input
              type="search"
              class="role-input"
              aria-label={text.search}
              placeholder={text.search}
              value={props.filters.query}
              onInput={(event) =>
                props.onFilter({ query: event.currentTarget.value })
              }
            />
            <Dropdown
              label={text.assignees}
              value={props.filters.assignee}
              onChange={(assignee) => props.onFilter({ assignee })}
              options={[
                { value: "", label: text.allAssignees },
                { value: noAssignee, label: text.unassigned },
                ...assignees().map((person) => ({
                  value: assigneeKey(person),
                  label: assigneeName(props.session, person),
                })),
              ]}
            />
            <Dropdown
              label={text.labels}
              value={props.filters.label}
              onChange={(label) => props.onFilter({ label })}
              options={[
                { value: "", label: text.allLabels },
                ...labels().map((label) => ({ value: label, label })),
              ]}
            />
          </div>
        </div>
        <Show when={error()}>
          {(message) => (
            <p class="role-error" role="alert">
              {message()}
            </p>
          )}
        </Show>
        <span class="team-sr-only" role="status">
          {notice()}
        </span>
        <Show
          when={
            visible().length === 0 &&
            (props.filters.view !== "board" || shown().length)
          }
        >
          <p class="muted">
            {props.filters.view === "archived" && !archived().length
              ? text.noArchived
              : text.noMatches}
          </p>
        </Show>
        <Show when={props.filters.view === "board"}>
          <div class="board-columns">
            <For each={columns}>
              {(column) => {
                const heading = createUniqueId();
                const items = createMemo(() => columnItems(column));
                const limit = createMemo(() =>
                  Math.max(
                    props.limits[column] ?? pageSize,
                    props.opener
                      ? revealLimit(
                          items(),
                          (task) => `board:${task.id}` === props.opener,
                        )
                      : 0,
                  ),
                );
                const page = createMemo(() => items().slice(0, limit()));
                return (
                  <section
                    class="board-column"
                    aria-labelledby={heading}
                    data-column={column}
                    data-drop={drop() === column ? "" : undefined}
                    onDragOver={(event) => {
                      if (dragged() && !busy()) {
                        event.preventDefault();
                        setDrop(column);
                      }
                    }}
                    onDrop={(event) => {
                      const task = props.session.task(dragged());
                      if (!task) return;
                      event.preventDefault();
                      const key =
                        event.target instanceof Element
                          ? event.target.closest<HTMLElement>(
                              "[data-board-card]",
                            )?.dataset.boardCard
                          : undefined;
                      const before = key ? props.session.task(key) : undefined;
                      onDrag(null);
                      if (before?.id === task.id) return;
                      void move(
                        task,
                        { status: column, before: before?.recordId ?? null },
                        false,
                      );
                    }}
                  >
                    <header class="board-column-head">
                      <h4 id={heading}>{text.columns[column]}</h4>
                      <span class="count">
                        {strings.number(items().length)}
                      </span>
                    </header>
                    <ol class="board-cards" aria-labelledby={heading}>
                      {cards(page, "", () => lanes()[column])}
                    </ol>
                    <Show when={items().length > limit()}>
                      <button
                        type="button"
                        class="quiet board-show-more"
                        onClick={(event) => {
                          const next = items()[limit()];
                          const trigger = event.currentTarget;
                          props.onLimit(column, limit() + pageSize);
                          if (next)
                            onSettled(() => {
                              const focused = document.activeElement;
                              if (
                                focused !== document.body &&
                                focused !== trigger
                              )
                                return;
                              root
                                ?.querySelector<HTMLElement>(
                                  `[data-opener="${CSS.escape(`board:${next.id}`)}"]`,
                                )
                                ?.focus();
                            });
                        }}
                      >
                        {text.showMore}
                      </button>
                    </Show>
                    <Show when={!items().length}>
                      <p class="board-column-empty muted">{text.emptyColumn}</p>
                    </Show>
                  </section>
                );
              }}
            </For>
          </div>
        </Show>
        <Show when={props.filters.view === "people"}>
          <div class="board-groups">
            <For each={groups()}>
              {([key, group]) => (
                <section class="board-column">
                  <h4>{group.label}</h4>
                  <ol class="board-cards" aria-label={group.label}>
                    {cards(() => group.tasks, key)}
                  </ol>
                </section>
              )}
            </For>
          </div>
        </Show>
        <Show when={props.filters.view === "archived"}>
          <ol class="board-cards board-groups" aria-label={text.archived}>
            {cards(visible, "archive")}
          </ol>
        </Show>
      </Show>
    </section>
  );
}
