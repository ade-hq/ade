import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { CoreError } from "../ipc/client";
import type {
  Common_Sprint,
  Common_SprintOutcome,
  Common_SprintOutcomeTask,
  Common_SprintStayingTask,
  Common_SprintTask,
  Common_SprintTaskOutcome,
  Common_sprint_preview_result,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { columns } from "./board";
import type { SprintActions, Task } from "./team-source";
import { createReadPacer } from "../usage/refresh";

const order = { active: 0, planned: 1, completed: 2 };

export function createSprints(actions: SprintActions) {
  const [items, setItems] = createSignal<Common_Sprint[]>([]);
  const [available, setAvailable] = createSignal(false);
  const [loadFailed, setLoadFailed] = createSignal(false);
  const [changes, setChanges] = createSignal(0);
  let revision = 0;

  const visit = new AbortController();
  const reads = createReadPacer(0, async (background) => {
    const request = revision;
    try {
      const result = await actions.list(background, visit.signal);
      if (request !== revision) return;
      setItems(result);
      setAvailable(true);
      setLoadFailed(false);
    } catch (error) {
      if (request !== revision) return;
      // Older cores still support the board.
      const unsupported =
        error instanceof CoreError &&
        (error.code === "unknown_op" || error.code === "unsupported");
      if (unsupported) setAvailable(false);
      setLoadFailed(!unsupported);
    }
  });
  const refresh = (background = false) => {
    if (!background) revision++;
    return reads.poke(background);
  };
  function watch(open: () => boolean) {
    createEffect(
      () => (open() ? changes() : undefined),
      (version, previous) => {
        if (version !== undefined) void refresh(previous !== undefined);
      },
    );
  }
  onCleanup(() => {
    revision++;
    reads.stop();
    visit.abort();
  });

  const list = createMemo(() =>
    [...items()].sort(
      (a, b) => order[a.state] - order[b.state] || b.id.localeCompare(a.id),
    ),
  );
  const assignable = createMemo(() =>
    list().filter((sprint) => sprint.state !== "completed"),
  );
  const record = (sprint: Common_Sprint) => {
    ++revision;
    setItems((old) => [
      sprint,
      ...old
        .filter((item) => item.id !== sprint.id)
        .map((item) =>
          sprint.state === "active" && item.state === "active"
            ? { ...item, state: "completed" as const }
            : item,
        ),
    ]);
    void refresh();
  };
  return {
    actions,
    available,
    list,
    assignable,
    loadFailed,
    refresh,
    record,
    watch,
    invalidate: () => setChanges((count) => count + 1),
  };
}

export type ProjectSprints = ReturnType<typeof createSprints>;

export function completedSprintForDoneTask(
  sprints: ProjectSprints | undefined,
  task: Pick<Task, "board"> | undefined,
) {
  const board = task?.board;
  if (board?.status !== "done" || !board.sprint_id) return;
  return sprints
    ?.list()
    .find(
      (sprint) => sprint.id === board.sprint_id && sprint.state === "completed",
    );
}

export function sprintOptions(sprints: readonly Common_Sprint[]) {
  return sprints.map((sprint) => ({
    value: sprint.id,
    label: sprint.name,
    group: strings.team.sprint.states[sprint.state],
  }));
}

export function calendarDate(date: Date = new Date()) {
  return [
    String(date.getFullYear()).padStart(4, "0"),
    String(date.getMonth() + 1).padStart(2, "0"),
    String(date.getDate()).padStart(2, "0"),
  ].join("-");
}

export function daysLeft(end: string, today: string = calendarDate()) {
  return Math.max(0, (Date.parse(end) - Date.parse(today)) / 86_400_000 + 1);
}

export function sprintDates(start: string, end: string) {
  const format = new Intl.DateTimeFormat(strings.locale, {
    dateStyle: "medium",
    timeZone: "UTC",
  });
  return format.formatRange(new Date(start), new Date(end));
}

export function sprintProgress(tasks: readonly Pick<Task, "board">[]) {
  let done = 0;
  let total = 0;
  for (const { board } of tasks) {
    if (!board || board.archived_at) continue;
    total++;
    if (board.status === "done") done++;
  }
  return { done, total };
}

export function outcomeOf(
  task: Common_SprintOutcomeTask,
  outcome: Common_SprintOutcome,
): Common_SprintTaskOutcome {
  return (
    task.outcome ??
    (task.status === "done"
      ? { kind: "done" }
      : { kind: "moved", destination_id: outcome.destination_id })
  );
}

export function sprintErrorReason(error: unknown) {
  return error instanceof CoreError ? error.payload.details.reason : undefined;
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function isSprintTask(value: unknown): value is Common_SprintTask {
  return (
    isObject(value) &&
    typeof value.task_id === "string" &&
    typeof value.key === "string" &&
    typeof value.title === "string" &&
    columns.some((column) => column === value.status)
  );
}

function isStayingTask(value: unknown): value is Common_SprintStayingTask {
  return (
    isObject(value) &&
    (value.reason === "done" || value.reason === "archived") &&
    isSprintTask(value)
  );
}

export function changedPreview(
  error: unknown,
  previous: Common_sprint_preview_result,
): Common_sprint_preview_result | undefined {
  if (!(error instanceof CoreError) || error.code !== "conflict") return;
  const { reason, preview } = error.payload.details;
  if (
    reason === "sprint_preview_changed" &&
    isObject(preview) &&
    preview.sprint_id === previous.sprint_id &&
    preview.destination_id === previous.destination_id &&
    typeof preview.preview_token === "string" &&
    Array.isArray(preview.tasks) &&
    preview.tasks.every(isSprintTask) &&
    Array.isArray(preview.staying) &&
    preview.staying.every(isStayingTask)
  ) {
    return {
      sprint_id: previous.sprint_id,
      destination_id: previous.destination_id,
      preview_token: preview.preview_token,
      tasks: preview.tasks,
      staying: preview.staying,
    };
  }
}
