// The task board: how many tasks are on each step of the path, then every open
// task with its path and the step it is on, what needs attention first; closed
// tasks collapse under one row.
import { For, Show, createMemo, createUniqueId } from "solid-js";
import { ChevronDown } from "../components/icons";
import { strings } from "../strings";
import {
  Badge,
  StepperInline,
  holderProblem,
  stepPosition,
  taskTone,
} from "./parts";
import type { TeamSession } from "./session";
import { outcomeLabel } from "./TaskParts";
import { isClosed, taskSteps, type Task } from "./team-source";

const text = strings.team;

/** Open tasks the board shows before «Показать все». */
const shownOpen = 8;

function TaskRow(props: {
  session: TeamSession;
  task: Task;
  onOpen: (taskId: string, opener: string) => void;
}) {
  const titleId = createUniqueId();
  const detailsId = createUniqueId();
  const problem = () => holderProblem(props.session, props.task);
  const round = () =>
    isClosed(props.task)
      ? 0
      : (props.task.rounds?.used ?? props.task.review?.round ?? 0);
  const meta = () => {
    const parts: string[] = [];
    if (props.task.holder)
      parts.push(text.tasks.holder(props.session.partyName(props.task.holder)));
    if (round() > 0) parts.push(text.tasks.round(round()));
    parts.push(text.ago(props.task.updatedMinutes));
    return parts.join(" · ");
  };
  const status = () =>
    props.task.status === "closed" && props.task.outcome
      ? outcomeLabel(props.task.outcome, props.task.close?.supersededBy ?? null)
      : text.taskStatus[props.task.status];
  return (
    <button
      type="button"
      class="task-row"
      data-opener={`board:${props.task.id}`}
      data-status={props.task.status}
      aria-labelledby={titleId}
      aria-describedby={detailsId}
      onClick={() => props.onOpen(props.task.id, `board:${props.task.id}`)}
    >
      <span class="task-row-text">
        <span id={titleId} class="task-row-title">
          <span class="task-id" translate="no">
            {props.task.id}
          </span>{" "}
          {props.task.title}
        </span>
        <span id={detailsId} class="task-row-details">
          <span class="team-badges">
            <Badge tone={taskTone[props.task.status]}>{status()}</Badge>
            <Show when={problem()}>
              {(label) => <Badge tone="danger">{label()}</Badge>}
            </Show>
          </span>
          <span class="task-row-meta">{meta()}</span>
          <span class="team-sr-only">{stepPosition(props.task)}</span>
        </span>
      </span>
      <StepperInline task={props.task} />
    </button>
  );
}

function TaskList(props: {
  session: TeamSession;
  tasks: readonly Task[];
  label: string;
  id?: string;
  onOpen: (taskId: string, opener: string) => void;
}) {
  return (
    <ul class="task-list" id={props.id} aria-label={props.label}>
      <For each={props.tasks}>
        {(task) => (
          <li>
            <TaskRow
              session={props.session}
              task={task}
              onOpen={props.onOpen}
            />
          </li>
        )}
      </For>
    </ul>
  );
}

/**
 * Closed tasks: collapsed to a count, like the shell's worktree row. «Влиты»
 * while every one was merged, «Закрыты» once one ended otherwise.
 */
function MergedTasks(props: {
  session: TeamSession;
  tasks: readonly Task[];
  expanded: boolean;
  onToggle: () => void;
  onOpen: (taskId: string, opener: string) => void;
}) {
  const expanded = () => props.expanded;
  const panelId = createUniqueId();
  const label = () =>
    props.tasks.every((task) => task.status === "merged")
      ? text.tasks.merged
      : text.tasks.closed;
  return (
    <section class="row-group merged-tasks">
      <h4 class="row-heading">
        <button
          type="button"
          class="row-toggle"
          aria-expanded={expanded() ? "true" : "false"}
          aria-controls={panelId}
          onClick={() => props.onToggle()}
        >
          <span class="row-title">{label()}</span>{" "}
          <span class="count">{strings.number(props.tasks.length)}</span>
          <span class="chevron">
            <ChevronDown />
          </span>
        </button>
      </h4>
      <div id={panelId} class="row-panel" hidden={!expanded()}>
        <Show when={expanded()}>
          <TaskList
            session={props.session}
            tasks={props.tasks}
            label={label()}
            onOpen={props.onOpen}
          />
        </Show>
      </div>
    </section>
  );
}

export function TaskBoard(props: {
  session: TeamSession;
  /** Kept by the region, so the list is still open on the way back. */
  mergedExpanded: boolean;
  onToggleMerged: () => void;
  /** Every open task, or only the first `shownOpen`. Kept by the region too. */
  allOpen: boolean;
  onToggleAllOpen: () => void;
  onOpenTask: (taskId: string, opener: string) => void;
}) {
  const titleId = createUniqueId();
  const listId = createUniqueId();
  const tasks = () => props.session.team.tasks;

  /** What needs the owner or is stuck comes first, then by step, latest first. */
  const rank = (task: Task) =>
    task.status === "owner"
      ? 0
      : task.status === "returned" || task.status === "failed"
        ? 1
        : holderProblem(props.session, task)
          ? 2
          : task.status === "working"
            ? 3
            : 4;
  const open = createMemo(() =>
    tasks()
      .filter((task) => !isClosed(task))
      .sort(
        (a, b) =>
          rank(a) - rank(b) ||
          taskSteps.indexOf(b.step) - taskSteps.indexOf(a.step),
      ),
  );
  const shown = createMemo(() =>
    props.allOpen ? open() : open().slice(0, shownOpen),
  );
  const merged = createMemo(() => tasks().filter((task) => isClosed(task)));
  const onStep = (step: Task["step"]) =>
    open().filter((task) => task.step === step).length;

  return (
    <section class="team-section" aria-labelledby={titleId}>
      <div class="team-section-head">
        <h3 id={titleId} tabindex="-1" data-view-title>
          {text.tasks.title}
        </h3>
        <span class="count">{strings.number(tasks().length)}</span>
      </div>
      <Show
        when={tasks().length > 0}
        fallback={
          <div class="region-empty">
            <p class="empty-title">{text.tasks.empty}</p>
            <p class="muted">{text.tasks.emptyText}</p>
          </div>
        }
      >
        <ol class="pipeline" aria-label={text.tasks.pipeline}>
          <For each={taskSteps}>
            {(step) => (
              <li
                class="pipeline-step"
                data-empty={onStep(step) === 0 ? "" : undefined}
                aria-label={text.tasks.onStep(text.steps[step], onStep(step))}
              >
                <span class="pipeline-name">{text.steps[step]}</span>
                <span class="pipeline-count">
                  {strings.number(onStep(step))}
                </span>
              </li>
            )}
          </For>
        </ol>
        <Show when={open().length > 0}>
          <TaskList
            session={props.session}
            tasks={shown()}
            label={text.tasks.active}
            id={listId}
            onOpen={props.onOpenTask}
          />
          <Show when={open().length > shownOpen}>
            <button
              type="button"
              class="quiet team-more"
              aria-expanded={props.allOpen ? "true" : "false"}
              aria-controls={listId}
              onClick={() => props.onToggleAllOpen()}
            >
              {props.allOpen
                ? text.tasks.showFewer
                : text.tasks.showAll(open().length)}
            </button>
          </Show>
        </Show>
        <Show when={merged().length > 0}>
          <MergedTasks
            session={props.session}
            tasks={merged()}
            expanded={props.mergedExpanded}
            onToggle={props.onToggleMerged}
            onOpen={props.onOpenTask}
          />
        </Show>
      </Show>
    </section>
  );
}
