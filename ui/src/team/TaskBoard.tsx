import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  untrack,
} from "solid-js";
import { Dropdown } from "../shell/Dropdown";
import { MoreMenu } from "../shell/MoreMenu";
import { isRendered } from "../format";
import type { Common_Sprint } from "../ipc/wire.generated";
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
import { ownStepChip } from "./task-strictness";
import { createAnswerView, type AnswerView } from "../core/parts";
import { createStopClock } from "./stop";
import type { TeamSession } from "./session";
import {
  SprintCompletion,
  SprintEditor,
  SprintHeader,
  SprintOutcome,
  startSprintError,
} from "./SprintPanel";
import { completedSprintForDoneTask, sprintOptions } from "./sprints";
import { outcomeLabel } from "./TaskParts";
import type { Task } from "./team-source";

const text = strings.team.board;
const sprintText = strings.team.sprint;

export interface BoardFilters {
  query: string;
  assignee: string;
  label: string;
  view: "board" | "people" | "archived";
}

const noAssignee = "unassigned";
const pageSize = 50;
const backlogPage = 12;

export type BoardLimits = Partial<Record<BoardStatus, number>>;

function revealLimit(
  items: readonly Task[],
  matches: (task: Task) => boolean,
  size = pageSize,
) {
  return Math.ceil((items.findIndex(matches) + 1) / size) * size;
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
  canAssign: boolean;
  busy: boolean;
  lane?: readonly Task[];
  onDrag: (id: string | null) => void;
  /** Why the card did not move. */
  moveError: string;
  place: AnswerView["place"];
  onMove: (task: Task, move: Move) => void;
  onAssigned: (taskId: string, opener: string) => void;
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
  const now = createStopClock(
    () => props.task.holderStop,
    () => props.task.holderWarning,
  );
  const problem = () => holderProblem(props.session, props.task, now());
  /** A task that waits for its first holder has no state to name yet. */
  const stated = () =>
    Boolean(
      props.task.holder ||
      !props.task.recordId ||
      props.task.status !== "waiting",
    );
  const done = () =>
    props.childrenTasks.filter((task) => boardStatus(task) === "done").length;
  const index = () =>
    props.lane?.findIndex((task) => task.id === props.task.id) ?? -1;
  const canMoveLater = () =>
    index() >= 0 && index() < (props.lane?.length ?? 0) - 1;
  const round = () => props.task.rounds?.used ?? props.task.review?.round ?? 0;
  const move = (status: BoardStatus, before: string | null) =>
    props.onMove(props.task, { status, before });
  const [assigning, setAssigning] = createSignal(false);
  const [assignmentError, setAssignmentError] = createSignal("");
  const assigned = createAnswerView(assignmentError, assigning);
  const membership = () => props.task.board?.sprint_id ?? null;
  const targets = () =>
    props.session.sprints
      ?.assignable()
      .filter((sprint) => sprint.id !== membership()) ?? [];
  let menuToggle: HTMLButtonElement | undefined;
  const assign = async (destination: string | null) => {
    if (!props.session.board || !props.canAssign || assigning()) return;
    const { id } = props.task;
    const opener = props.opener;
    const before = document.activeElement;
    setAssigning(true);
    setAssignmentError("");
    try {
      await props.session.board.update(id, {
        board: { sprint_id: destination },
      });
      if (
        document.activeElement === document.body ||
        document.activeElement === before
      )
        props.onAssigned(id, opener);
    } catch (error) {
      setAssignmentError(boardError(error));
      void props.session.sprints?.refresh();
      if (
        document.activeElement === document.body &&
        menuToggle &&
        isRendered(menuToggle)
      )
        menuToggle.focus();
    } finally {
      setAssigning(false);
    }
  };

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
        <Show
          when={
            props.canMove ||
            (props.canAssign && (targets().length || membership()))
          }
        >
          <MoreMenu
            class="board-move"
            label={text.moveTask(props.task.id)}
            toggleRef={(button) => {
              menuToggle = button;
              button.dataset.boardMove = props.task.id;
            }}
          >
            <Show when={props.canMove}>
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
            </Show>
            <Show when={props.canAssign}>
              <For each={targets()} keyed={(sprint) => sprint.id}>
                {(sprint) => (
                  <button
                    class="sprint-menu-item"
                    type="button"
                    title={sprintText.addNamed(sprint().name)}
                    disabled={props.busy || assigning()}
                    onClick={() => void assign(sprint().id)}
                  >
                    {sprintText.addNamed(sprint().name)}
                  </button>
                )}
              </For>
              <Show when={membership()}>
                <button
                  type="button"
                  disabled={props.busy || assigning()}
                  onClick={() => void assign(null)}
                >
                  {sprintText.remove}
                </button>
              </Show>
            </Show>
          </MoreMenu>
        </Show>
      </div>
      <Show when={props.moveError}>
        {(message) => (
          <p class="role-error press-answer" role="alert" ref={props.place}>
            {message()}
          </p>
        )}
      </Show>
      <Show when={assignmentError()}>
        {(message) => (
          <p class="role-error press-answer" role="alert" ref={assigned.place}>
            {message()}
          </p>
        )}
      </Show>
      <div class="board-card-state" id={detailsId}>
        <Show when={stated() || ownStepChip(props.task.strictness)}>
          <div class="board-chips">
            <Show when={stated()}>
              <Show
                when={problem()}
                fallback={
                  <Badge tone={taskTone[props.task.status]}>{status()}</Badge>
                }
              >
                {(stop) => (
                  <Badge tone={stop().tone} wraps>
                    {stop().words}
                  </Badge>
                )}
              </Show>
            </Show>
            <Show when={ownStepChip(props.task.strictness)}>
              {(chip) => (
                <span class="board-step" title={chip().hint}>
                  <Badge tone="muted">{chip().label}</Badge>
                </span>
              )}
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
          <span class="board-meta">
            {props.task.rounds?.partPlan
              ? strings.team.task.roundWithParts(
                  props.task.rounds.partPlan.round,
                  props.task.rounds.max,
                  props.task.rounds.partPlan.declared,
                )
              : strings.team.tasks.round(round())}
          </span>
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
  sprintId: string;
  onSprint: (id: string) => void;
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
  const answer = createAnswerView(error, busy);
  const [notice, setNotice] = createSignal("");
  const [mode, setMode] = createSignal<"create" | "edit" | "complete">();
  const [starting, setStarting] = createSignal(false);
  const [startError, setStartError] = createSignal("");
  const [completed, setCompleted] = createSignal<Common_Sprint>();
  const [completedElsewhere, setCompletedElsewhere] = createSignal<string>();
  const [backlogLimit, setBacklogLimit] = createSignal(backlogPage);
  const backlogHeading = createUniqueId();
  let sprintOpener: HTMLButtonElement | undefined;
  let root: HTMLElement | undefined;
  let mounted = true;
  onCleanup(() => {
    mounted = false;
  });
  const writable = () =>
    Boolean(props.session.board && props.session.team.ready);
  const sprints = props.session.sprints;
  const selected = createMemo(() =>
    sprints?.list().find((sprint) => sprint.id === props.sprintId),
  );
  const sprintWritable = () => sprints?.available() === true && writable();
  const activeSprint = () =>
    sprints?.list().find((sprint) => sprint.state === "active");
  const tasks = () => props.session.team.tasks;
  const inScope = createMemo(() => {
    const id = selected()?.id;
    return id
      ? tasks().filter((task) => task.board?.sprint_id === id)
      : tasks();
  });
  const active = createMemo(() =>
    inScope().filter((task) => !task.board?.archived_at),
  );
  const archived = createMemo(() =>
    inScope().filter((task) => task.board?.archived_at),
  );
  const backlog = createMemo(() =>
    tasks()
      .filter((task) => !task.board?.archived_at && !task.board?.sprint_id)
      .sort(boardOrder),
  );
  const shownBacklog = () =>
    Math.max(
      backlogLimit(),
      revealLimit(
        backlog(),
        (task) => props.opener === `board:${task.id}:sprint-backlog`,
        backlogPage,
      ),
    );
  // ADE-77 (ui.md 3.1): each filter as a value of its own, since the filters
  // arrive as a new object on every key: a key in the search re-runs nothing
  // that reads only the others.
  const view = createMemo(() => props.filters.view);
  const assignee = createMemo(() => props.filters.assignee);
  const label = createMemo(() => props.filters.label);
  const query = createMemo(() => props.filters.query);
  const shown = () => (view() === "archived" ? archived() : active());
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
  const columnItems = (column: BoardStatus) => byColumn().get(column) ?? [];
  const visible = createMemo(() => {
    const chosen = assignee();
    const tag = label();
    const term = query().trim().toLocaleLowerCase(strings.locale);
    return shown()
      .filter((task) => {
        const people = task.board?.assignees ?? [];
        return (
          (!term ||
            `${task.id} ${task.title}`
              .toLocaleLowerCase(strings.locale)
              .includes(term)) &&
          (!tag || task.board?.labels.includes(tag)) &&
          (!chosen ||
            (chosen === noAssignee
              ? people.length === 0
              : people.some((person) => assigneeKey(person) === chosen)))
        );
      })
      .sort(boardOrder);
  });
  // ADE-77 (ui.md 3.2): one pass over the shown tasks for all four columns.
  const byColumn = createMemo(() => {
    const lists = new Map<BoardStatus, Task[]>();
    for (const task of visible()) {
      const column = boardStatus(task);
      const list = lists.get(column);
      if (list) list.push(task);
      else lists.set(column, [task]);
    }
    return lists;
  });
  // ADE-77 (ui.md 3.2): the lanes a card moves in, all four from one pass over
  // the active tasks; the search does not touch them.
  const lanes = createMemo(() => {
    const lists: Record<BoardStatus, Task[]> = {
      backlog: [],
      todo: [],
      in_progress: [],
      done: [],
    };
    for (const task of active()) lists[boardStatus(task)].push(task);
    for (const list of Object.values(lists)) list.sort(boardOrder);
    return lists;
  });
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
  const focusAfter = (find: () => HTMLElement | undefined | null) => {
    const before = document.activeElement;
    onSettled(() => {
      if (
        !mounted ||
        (document.activeElement !== document.body &&
          document.activeElement !== before)
      )
        return;
      const target = find();
      if (target && isRendered(target)) target.focus();
    });
  };
  const focusSprint = () =>
    root?.querySelector<HTMLElement>(
      ".sprint-header h4, .sprint-picker button",
    );
  const openMode = (
    next: NonNullable<ReturnType<typeof mode>>,
    opener: HTMLButtonElement,
  ) => {
    sprintOpener = opener;
    setMode(next);
  };
  const closeMode = () => {
    focusAfter(() => sprintOpener);
    setMode(undefined);
  };
  const saveSprint = (sprint: Common_Sprint) => {
    sprints?.record(sprint);
    if (!mounted) return;
    focusAfter(() => root?.querySelector<HTMLElement>(".sprint-header h4"));
    props.onSprint(sprint.id);
    setStartError("");
    setMode(undefined);
  };
  const refreshCompletedSprint = async (id: string) => {
    const editing = mode();
    await sprints?.refresh();
    if (
      !mounted ||
      mode() !== editing ||
      selected()?.id !== id ||
      selected()?.state !== "completed"
    )
      return;
    const focused = document.activeElement;
    if (
      focused === document.body ||
      (focused &&
        root?.contains(focused) &&
        focused.closest(".sprint-editor, .sprint-completion"))
    )
      focusAfter(focusSprint);
    setCompletedElsewhere(id);
    setMode(undefined);
  };
  const start = async () => {
    const sprint = selected();
    if (
      !sprints ||
      !sprint ||
      starting() ||
      mode() ||
      activeSprint() ||
      !sprintWritable()
    )
      return;
    const before = document.activeElement;
    setStarting(true);
    setStartError("");
    try {
      const started = await sprints.actions.start(sprint.id);
      sprints.record(started);
      if (!mounted || selected()?.id !== sprint.id) return;
      if (
        document.activeElement === before ||
        document.activeElement === document.body
      )
        focusAfter(() => root?.querySelector<HTMLElement>(".sprint-header h4"));
      setNotice(sprintText.started);
    } catch (error) {
      const alreadyActive = startSprintError(error);
      if (alreadyActive) await sprints.refresh();
      if (
        mounted &&
        selected()?.id === sprint.id &&
        !(alreadyActive && activeSprint())
      )
        setStartError(boardError(error));
    } finally {
      setStarting(false);
    }
  };
  const move = async (task: Task, target: Move, restoreFocus: boolean) => {
    const actions = props.session.board;
    if (!actions || !writable() || busy()) return;
    const moveSelector = `[data-board-move="${CSS.escape(task.id)}"]`;
    const source = restoreFocus
      ? root?.querySelector(moveSelector)?.closest("[data-board-card]")
      : undefined;
    const focused = document.activeElement;
    answer.pressed(task.id);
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
          // The expanded column commits before we look for its move button.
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
      }
    }
  };
  const cards = (
    items: () => readonly Task[],
    group: string,
    lane?: () => readonly Task[],
  ) => (
    <For each={items()} keyed={(task) => task.id}>
      {(task) => (
        <TaskCard
          session={props.session}
          task={task()}
          opener={
            group && group !== "archive"
              ? `board:${task().id}:${group}`
              : `board:${task().id}`
          }
          childrenTasks={children().get(task().recordId ?? "") ?? []}
          canMove={Boolean(lane && writable() && task().recordId)}
          canAssign={Boolean(
            sprintWritable() &&
            task().recordId &&
            !task().board?.archived_at &&
            !completedSprintForDoneTask(sprints, task()),
          )}
          busy={busy()}
          lane={lane?.()}
          onDrag={onDrag}
          moveError={lane && answer.at(task().id) ? error() : ""}
          place={answer.place}
          onMove={(task, target) => void move(task, target, true)}
          onAssigned={(id, opener) => {
            setNotice(sprintText.assigned);
            focusAfter(() => {
              const title = root?.querySelector<HTMLElement>(
                `[data-opener="${CSS.escape(opener)}"]`,
              );
              return (
                title
                  ?.closest("[data-board-card]")
                  ?.querySelector<HTMLElement>("[data-board-move]") ??
                title ??
                root?.querySelector<HTMLElement>(
                  `[data-board-move="${CSS.escape(id)}"]`,
                ) ??
                focusSprint()
              );
            });
          }}
          onOpen={props.onOpenTask}
        />
      )}
    </For>
  );
  const cardAnswers = () =>
    props.filters.view === "board" &&
    visible().some((task) => answer.at(task.id));
  const hasBoard = () => Boolean(sprints?.list().length || tasks().length);
  const newTaskInHeading = () =>
    Boolean(
      props.session.board &&
      (hasBoard() || sprints?.available()) &&
      !mode() &&
      selected()?.state !== "completed",
    );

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
        <Show when={shown().length && selected()?.state !== "completed"}>
          <span class="count">{strings.number(shown().length)}</span>
        </Show>
        <Show when={sprints?.available() || newTaskInHeading()}>
          <div class="board-heading-actions">
            <Show when={sprints?.available()}>
              <button
                type="button"
                class="quiet sprint-new"
                aria-expanded={mode() === "create" ? "true" : "false"}
                disabled={!sprintWritable() || Boolean(mode()) || starting()}
                onClick={(event) => openMode("create", event.currentTarget)}
              >
                {sprintText.new}
              </button>
            </Show>
            <Show when={newTaskInHeading()}>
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
        </Show>
      </div>
      <Show when={sprints?.loadFailed()}>
        <div class="sprint-load-error">
          <p class="role-error" role="alert">
            {sprintText.loadFailed}
          </p>
          <button
            type="button"
            class="quiet"
            onClick={() => void sprints?.refresh()}
          >
            {strings.team.retry}
          </button>
        </div>
      </Show>
      <span class="team-sr-only" role="status">
        {notice()}
      </span>
      <Show when={mode() === "create" && sprints}>
        {(model) => (
          <SprintEditor
            sprints={model()}
            opener={sprintOpener}
            onCancel={closeMode}
            onSave={saveSprint}
          />
        )}
      </Show>
      <Show when={mode() !== "create"}>
        <Show
          when={hasBoard()}
          fallback={
            <div class="region-empty board-empty">
              <p>{props.single ? text.empty : strings.team.tasks.empty}</p>
              <Show when={props.session.board && !newTaskInHeading()}>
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
            <Show when={selected()?.state !== "completed" && !mode()}>
              <div class="board-views">
                <For each={["board", "people", "archived"] as const}>
                  {(view) => (
                    <button
                      type="button"
                      class="project-tab"
                      aria-pressed={
                        props.filters.view === view ? "true" : "false"
                      }
                      onClick={() =>
                        props.onFilter({ view, label: "", assignee: "" })
                      }
                    >
                      {view === "people" ? text.who : text[view]}
                    </button>
                  )}
                </For>
              </div>
            </Show>
            <div class="board-filters">
              <Show when={sprints?.list().length}>
                <Dropdown
                  class="sprint-picker sprint-options"
                  label={sprintText.picker}
                  value={selected()?.id ?? ""}
                  options={[
                    { value: "", label: sprintText.allTasks },
                    ...sprintOptions(sprints?.list() ?? []),
                  ]}
                  disabled={Boolean(mode()) || starting()}
                  onChange={(id) => {
                    setStartError("");
                    setBacklogLimit(backlogPage);
                    props.onSprint(id);
                  }}
                />
              </Show>
              <Show when={selected()?.state !== "completed" && !mode()}>
                <input
                  type="search"
                  class="role-input"
                  aria-label={text.search}
                  placeholder={text.searchPlaceholder}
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
              </Show>
            </div>
          </div>
          <Show when={selected()}>
            {(sprint) => (
              <SprintHeader
                sprint={sprint()}
                tasks={inScope()}
                active={activeSprint()}
                writable={sprintWritable()}
                editing={mode() === "edit"}
                completing={mode() === "complete"}
                onEdit={(opener) => openMode("edit", opener)}
                onStart={() => void start()}
                starting={starting()}
                startError={startError()}
                onComplete={(opener) => openMode("complete", opener)}
              />
            )}
          </Show>
          <Show
            when={
              completedElsewhere() && completedElsewhere() === selected()?.id
            }
          >
            <div class="sprint-panel" role="status">
              <p class="muted">{sprintText.completedElsewhere}</p>
            </div>
          </Show>
          <Show when={mode() === "edit" && selected() && sprints}>
            {(model) => (
              <SprintEditor
                sprints={model()}
                sprint={selected()}
                opener={sprintOpener}
                onCancel={closeMode}
                onSave={saveSprint}
                onAlreadyCompleted={refreshCompletedSprint}
              />
            )}
          </Show>
          <Show when={mode() === "complete" && selected() && sprints}>
            {(model) => (
              <Show when={selected()}>
                {(sprint) => (
                  <SprintCompletion
                    sprint={sprint()}
                    sprints={model()}
                    writable={sprintWritable()}
                    opener={sprintOpener}
                    onCancel={closeMode}
                    onAlreadyCompleted={refreshCompletedSprint}
                    onComplete={(result) => {
                      setCompleted(result);
                      saveSprint(result);
                      setNotice(sprintText.finished);
                    }}
                  />
                )}
              </Show>
            )}
          </Show>
          <Show
            when={
              !mode() && selected()?.state === "completed"
                ? selected()?.id
                : undefined
            }
            keyed
          >
            <SprintOutcome
              sprint={selected()!}
              saved={
                completed()?.id === selected()?.id ? completed() : undefined
              }
              sprints={sprints!}
              ready={props.session.team.ready === true}
            />
          </Show>
          <Show when={!mode() && selected()?.state !== "completed"}>
            <div
              class={[
                "sprint-work",
                selected()?.state === "planned" &&
                  props.filters.view !== "archived" &&
                  "sprint-planning",
              ]}
            >
              <div class="sprint-work-board">
                {/* The card that did not move says so itself, while it is on the board. */}
                <Show when={!cardAnswers() && error()}>
                  {(message) => (
                    <p
                      class="role-error press-answer"
                      role="alert"
                      ref={answer.place}
                    >
                      {message()}
                    </p>
                  )}
                </Show>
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
                        const page = createMemo(() =>
                          items().slice(0, limit()),
                        );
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
                              const before = key
                                ? props.session.task(key)
                                : undefined;
                              onDrag(null);
                              if (before?.id === task.id) return;
                              void move(
                                task,
                                {
                                  status: column,
                                  before: before?.recordId ?? null,
                                },
                                false,
                              );
                            }}
                          >
                            <header class="board-column-head">
                              <h4 id={heading}>{text.columns[column]}</h4>
                              <Show when={items().length}>
                                <span class="count">
                                  {strings.number(items().length)}
                                </span>
                              </Show>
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
                              <p class="board-column-empty muted">
                                {text.emptyColumn}
                              </p>
                            </Show>
                          </section>
                        );
                      }}
                    </For>
                  </div>
                </Show>
                <Show when={props.filters.view === "people"}>
                  <div class="board-groups">
                    <For each={groups()} keyed={([key]) => key}>
                      {(entry) => {
                        const [key] = untrack(entry);
                        const taskCards = cards(() => entry()[1].tasks, key);
                        return (
                          <section class="board-column">
                            <h4>{entry()[1].label}</h4>
                            <ol
                              class="board-cards"
                              aria-label={entry()[1].label}
                            >
                              {taskCards}
                            </ol>
                          </section>
                        );
                      }}
                    </For>
                  </div>
                </Show>
                <Show when={props.filters.view === "archived"}>
                  <ol
                    class="board-cards board-groups"
                    aria-label={text.archived}
                  >
                    {cards(visible, "archive")}
                  </ol>
                </Show>
              </div>
              <Show
                when={
                  selected()?.state === "planned" &&
                  props.filters.view !== "archived"
                }
              >
                <section
                  class="board-column sprint-backlog"
                  aria-labelledby={backlogHeading}
                >
                  <header class="board-column-head">
                    <h4 id={backlogHeading}>{sprintText.unassigned}</h4>
                    <Show when={backlog().length}>
                      <span class="count">
                        {strings.number(backlog().length)}
                      </span>
                    </Show>
                  </header>
                  <Show
                    when={backlog().length}
                    fallback={<p class="muted">{sprintText.noUnassigned}</p>}
                  >
                    <ol class="board-cards" aria-labelledby={backlogHeading}>
                      {cards(
                        () => backlog().slice(0, shownBacklog()),
                        "sprint-backlog",
                      )}
                    </ol>
                    <Show when={backlog().length > shownBacklog()}>
                      <button
                        type="button"
                        class="quiet board-show-more"
                        onClick={() =>
                          setBacklogLimit(shownBacklog() + backlogPage)
                        }
                      >
                        {text.showMore}
                      </button>
                    </Show>
                  </Show>
                </section>
              </Show>
            </div>
          </Show>
        </Show>
      </Show>
    </section>
  );
}
