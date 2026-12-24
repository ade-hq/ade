import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
} from "solid-js";
import { CoreError } from "../ipc/client";
import type {
  Common_Sprint,
  Common_SprintDetails,
  Common_SprintTask,
  Common_sprint_preview_result,
} from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { boardError } from "./board";
import { Badge } from "./parts";
import { createAnswerView } from "../core/parts";
import {
  calendarDate,
  changedPreview,
  daysLeft,
  outcomeOf,
  sprintDates,
  sprintErrorReason,
  sprintOptions,
  sprintProgress,
  type ProjectSprints,
} from "./sprints";
import type { Task } from "./team-source";

const text = strings.team.sprint;
const board = strings.team.board;

export function SprintEditor(props: {
  sprints: ProjectSprints;
  sprint?: Common_Sprint;
  opener?: HTMLButtonElement;
  onCancel: () => void;
  onSave: (sprint: Common_Sprint) => void;
  onAlreadyCompleted?: (id: string) => Promise<void>;
}) {
  const today = calendarDate();
  const sprint = props.sprint;
  const [draft, setDraft] = createSignal<Common_SprintDetails>({
    name: sprint?.name ?? "",
    start_date: sprint?.start_date ?? today,
    end_date: sprint?.end_date ?? today,
    goal: sprint?.goal ?? "",
  });
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<unknown>();
  const answer = createAnswerView(error, busy);
  const formId = createUniqueId();
  const set = (field: keyof Common_SprintDetails, value: string) =>
    setDraft((old) => ({ ...old, [field]: value }));
  const badDates = () => draft().end_date < draft().start_date;
  let name: HTMLInputElement | undefined;
  onSettled(() => {
    if (
      document.activeElement === document.body ||
      document.activeElement === props.opener
    )
      name?.focus();
  });

  const save = async () => {
    if (busy() || badDates() || !draft().name.trim()) return;
    setBusy(true);
    setError(undefined);
    const details = { ...draft(), name: draft().name.trim() };
    try {
      const saved = sprint
        ? await props.sprints.actions.update(sprint.id, details)
        : await props.sprints.actions.create(details);
      props.onSave(saved);
    } catch (error) {
      setError(error);
      if (sprint && sprintErrorReason(error) === "sprint_completed")
        void props.onAlreadyCompleted?.(sprint.id);
    } finally {
      setBusy(false);
    }
  };

  return (
    <section class="sprint-panel sprint-editor" aria-labelledby={formId}>
      <h4 id={formId}>{sprint ? text.edit : text.new}</h4>
      <form
        class="board-form"
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <fieldset class="role-field" disabled={busy()}>
          <div class="role-field">
            <label for={formId + "-name"}>{text.name}</label>
            <input
              ref={(element) => (name = element)}
              id={formId + "-name"}
              class="role-input"
              required
              maxlength={120}
              value={draft().name}
              onInput={(event) => set("name", event.currentTarget.value)}
            />
          </div>
          <div class="board-form-pair">
            <For each={["start_date", "end_date"] as const}>
              {(field) => (
                <div class="role-field">
                  <label for={formId + field}>
                    {field === "start_date" ? text.startDate : text.endDate}
                  </label>
                  <input
                    id={formId + field}
                    type="date"
                    class="role-input"
                    required
                    min="0001-01-01"
                    max="9999-12-31"
                    value={draft()[field]}
                    aria-invalid={
                      field === "end_date" && badDates() ? "true" : undefined
                    }
                    aria-describedby={
                      field === "end_date" && badDates()
                        ? formId + "-dates"
                        : undefined
                    }
                    onInput={(event) => set(field, event.currentTarget.value)}
                  />
                </div>
              )}
            </For>
          </div>
          <Show when={badDates()}>
            <p class="role-error" id={formId + "-dates"}>
              {text.dateOrder}
            </p>
          </Show>
          <div class="role-field">
            <label for={formId + "-goal"}>{text.goal}</label>
            <textarea
              id={formId + "-goal"}
              class="role-input"
              maxlength={4096}
              rows={3}
              value={draft().goal}
              onInput={(event) => set("goal", event.currentTarget.value)}
            />
          </div>
        </fieldset>
        <Show when={error()}>
          {(refusal) => (
            <p class="role-error press-answer" role="alert" ref={answer.place}>
              {boardError(refusal())}
            </p>
          )}
        </Show>
        <div class="approval-actions">
          <button
            type="submit"
            class="primary"
            disabled={busy() || badDates() || !draft().name.trim()}
          >
            {sprint ? board.save : text.create}
          </button>
          <button
            type="button"
            class="quiet"
            disabled={busy()}
            onClick={props.onCancel}
          >
            {board.cancel}
          </button>
        </div>
      </form>
    </section>
  );
}

export function SprintHeader(props: {
  sprint: Common_Sprint;
  tasks: readonly Task[];
  active?: Common_Sprint;
  writable: boolean;
  editing: boolean;
  completing: boolean;
  onEdit: (opener: HTMLButtonElement) => void;
  onStart: () => void;
  starting: boolean;
  startError: string;
  onComplete: (opener: HTMLButtonElement) => void;
}) {
  const head = createUniqueId();
  const progress = createMemo(() => sprintProgress(props.tasks));
  const remaining = () => {
    const today = calendarDate();
    if (props.sprint.state === "completed") return "";
    if (props.sprint.state === "planned" && props.sprint.start_date > today)
      return text.startsIn(daysLeft(props.sprint.start_date, today) - 1);
    const days = daysLeft(props.sprint.end_date, today);
    return days === 0
      ? text.ended
      : days === 1
        ? text.endsToday
        : text.daysLeft(days);
  };

  return (
    <section class="sprint-panel sprint-header" aria-labelledby={head}>
      <div class="sprint-heading">
        <h4
          id={head}
          tabindex="-1"
          class="sprint-title"
          title={props.sprint.name}
        >
          {props.sprint.name}
        </h4>
        <Badge tone={props.sprint.state === "active" ? "ok" : "muted"}>
          {text.states[props.sprint.state]}
        </Badge>
      </div>
      <ul class="sprint-facts muted">
        <li>{sprintDates(props.sprint.start_date, props.sprint.end_date)}</li>
        <Show when={remaining()}>
          <li>{remaining()}</li>
        </Show>
        <Show when={props.sprint.state !== "completed" && progress().total}>
          <li>{text.progress(progress().done, progress().total)}</li>
        </Show>
      </ul>
      <Show when={props.sprint.goal}>
        <p class="sprint-goal" title={props.sprint.goal}>
          {props.sprint.goal}
        </p>
      </Show>
      <Show when={props.sprint.state === "planned" && props.active}>
        {(current) => (
          <p class="sprint-title muted" title={current().name} role="status">
            {text.activeAlready(current().name)}
          </p>
        )}
      </Show>
      <Show
        when={
          props.sprint.state !== "completed" &&
          (props.writable || props.startError)
        }
      >
        <div
          class="approval-actions"
          hidden={props.editing || props.completing}
        >
          <Show
            when={
              props.writable &&
              props.sprint.state === "planned" &&
              !props.active
            }
          >
            <button
              type="button"
              class="primary"
              aria-disabled={
                props.starting || props.editing ? "true" : undefined
              }
              onClick={props.onStart}
            >
              {text.start}
            </button>
          </Show>
          <Show when={props.writable && props.sprint.state === "active"}>
            <button
              type="button"
              class="primary"
              aria-expanded={props.completing ? "true" : "false"}
              disabled={props.editing || props.completing}
              onClick={(event) => props.onComplete(event.currentTarget)}
            >
              {text.complete}
            </button>
          </Show>
          <Show when={props.writable}>
            <button
              type="button"
              class="quiet"
              aria-expanded={props.editing ? "true" : "false"}
              disabled={props.starting || props.editing || props.completing}
              onClick={(event) => props.onEdit(event.currentTarget)}
            >
              {text.edit}
            </button>
          </Show>
        </div>
        <Show when={props.startError}>
          <p class="role-error" role="alert">
            {props.startError}
          </p>
        </Show>
      </Show>
    </section>
  );
}

function SprintTaskRows(props: {
  tasks: readonly (Pick<Common_SprintTask, "key" | "title"> & {
    label?: string;
  })[];
}) {
  return (
    <ul class="sprint-rows">
      <For each={props.tasks}>
        {(task) => (
          <li class="sprint-row" title={task.title}>
            <span class="sprint-title">
              <span class="task-id" translate="no">
                {task.key}
              </span>{" "}
              {task.title}
            </span>
            <Show when={task.label}>
              <span class="sprint-row-label muted">{task.label}</span>
            </Show>
          </li>
        )}
      </For>
    </ul>
  );
}

export function SprintCompletion(props: {
  sprint: Common_Sprint;
  sprints: ProjectSprints;
  writable: boolean;
  opener?: HTMLButtonElement;
  onCancel: () => void;
  onComplete: (sprint: Common_Sprint) => void;
  onAlreadyCompleted: (id: string) => Promise<void>;
}) {
  const headingId = createUniqueId();
  const destinationId = createUniqueId();
  const [destination, setDestination] = createSignal("");
  const [destinationName, setDestinationName] = createSignal("");
  const [preview, setPreview] = createSignal<Common_sprint_preview_result>();
  const [loading, setLoading] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [retrying, setRetrying] = createSignal(false);
  const [changed, setChanged] = createSignal(false);
  const [readFailed, setReadFailed] = createSignal(false);
  const [error, setError] = createSignal<unknown>();
  const answer = createAnswerView(error, busy);
  const planned = () =>
    props.sprints.list().filter((sprint) => sprint.state === "planned");
  const eligible = () =>
    planned().some((sprint) => sprint.id === destination()) || !destination();
  const canComplete = () =>
    props.writable &&
    Boolean(preview()) &&
    (retrying() || (props.sprint.state === "active" && eligible())) &&
    !busy();
  let request = 0;
  let disposed = false;
  onCleanup(() => {
    disposed = true;
  });
  let heading: HTMLHeadingElement | undefined;
  onSettled(() => {
    if (
      document.activeElement === document.body ||
      document.activeElement === props.opener
    )
      heading?.focus();
  });

  const load = async (target: string) => {
    const turn = ++request;
    if (target !== destination())
      setDestinationName(
        planned().find((sprint) => sprint.id === target)?.name ?? "",
      );
    setDestination(target);
    setLoading(true);
    setReadFailed(false);
    setError(undefined);
    setChanged(false);
    setPreview(undefined);
    try {
      const next = await props.sprints.actions.preview(
        props.sprint.id,
        target || null,
      );
      if (turn === request && !disposed) {
        if (Array.isArray(next.staying)) setPreview(next);
        else setReadFailed(true);
      }
    } catch (error) {
      if (turn !== request || disposed) return;
      setReadFailed(true);
      if (sprintErrorReason(error) === "sprint_not_active")
        void props.onAlreadyCompleted(props.sprint.id);
      else if (target) void props.sprints.refresh();
    } finally {
      if (turn === request && !disposed) setLoading(false);
    }
  };
  createEffect(
    () => props.writable,
    (ready) => {
      if (ready && !preview() && !busy()) void load(destination());
    },
  );
  createEffect(
    () => props.sprint.state,
    (state) => {
      if (state === "completed" && !busy() && !retrying())
        void props.onAlreadyCompleted(props.sprint.id);
    },
  );

  const finish = async () => {
    const submitted = preview();
    if (!submitted || !canComplete()) return;
    setBusy(true);
    setError(undefined);
    setChanged(false);
    try {
      const completed = await props.sprints.actions.complete(submitted);
      if (!disposed) props.onComplete(completed);
      else props.sprints.record(completed);
    } catch (error) {
      if (disposed) return;
      const needsReplay =
        !(error instanceof CoreError) || error.code === "op_in_progress";
      setRetrying(needsReplay);
      const replacement = changedPreview(error, submitted);
      if (replacement) {
        setPreview(replacement);
        setChanged(true);
      } else {
        setError(error);
        if (sprintErrorReason(error) === "sprint_not_active")
          void props.onAlreadyCompleted(props.sprint.id);
        else if (!needsReplay) void props.sprints.refresh();
      }
    } finally {
      if (!disposed) setBusy(false);
    }
  };

  return (
    <section class="sprint-panel sprint-completion" aria-labelledby={headingId}>
      <h4 id={headingId} ref={(element) => (heading = element)} tabindex="-1">
        {text.complete}
      </h4>
      <div class="role-field">
        <label for={destinationId}>{text.destination}</label>
        <Dropdown
          id={destinationId}
          label={text.destination}
          class="sprint-options"
          value={destination()}
          disabled={busy() || retrying()}
          options={[
            { value: "", label: board.columns.backlog },
            ...sprintOptions(planned()),
            ...(!eligible()
              ? [
                  {
                    value: destination(),
                    label: destinationName() || text.missingSprint,
                    disabled: true,
                  },
                ]
              : []),
          ]}
          onChange={(id) => void load(id)}
        />
        <Show when={!eligible() && !retrying()}>
          <p class="role-error" role="alert">
            {text.destinationChanged}
          </p>
        </Show>
      </div>
      <Show when={loading()}>
        <p class="muted" role="status">
          {strings.team.loading}
        </p>
      </Show>
      <Show when={readFailed() && eligible()}>
        <p class="role-error" role="alert">
          {text.previewFailed}
        </p>
        <button
          type="button"
          class="quiet"
          disabled={!props.writable}
          onClick={() => void load(destination())}
        >
          {strings.team.retry}
        </button>
      </Show>
      <Show when={changed()}>
        <p class="role-error" role="alert">
          {text.changed}
        </p>
      </Show>
      <Show when={preview()}>
        {(current) => (
          <div class="sprint-panel-body">
            <h5>{text.moving}</h5>
            <Show
              when={current().tasks.length}
              fallback={<p class="muted">{text.noneMoving}</p>}
            >
              <SprintTaskRows tasks={current().tasks} />
            </Show>
            <p class="muted">{text.staying}</p>
            <Show when={current().staying.length}>
              <SprintTaskRows
                tasks={current().staying.map((task) => ({
                  ...task,
                  label:
                    task.reason === "archived"
                      ? board.archived
                      : board.columns.done,
                }))}
              />
            </Show>
          </div>
        )}
      </Show>
      <Show when={error()}>
        {(refusal) => (
          <p class="role-error press-answer" role="alert" ref={answer.place}>
            {boardError(refusal())}
          </p>
        )}
      </Show>
      <div class="approval-actions">
        <button
          type="button"
          class="primary"
          aria-disabled={canComplete() ? undefined : "true"}
          onClick={() => void finish()}
        >
          {text.complete}
        </button>
        <button
          type="button"
          class="quiet"
          disabled={busy()}
          onClick={props.onCancel}
        >
          {board.cancel}
        </button>
      </div>
    </section>
  );
}

export function SprintOutcome(props: {
  sprint: Common_Sprint;
  saved?: Common_Sprint;
  sprints: ProjectSprints;
  ready: boolean;
}) {
  const id = props.sprint.id;
  const [outcome, setOutcome] = createSignal(props.saved?.outcome);
  const [failed, setFailed] = createSignal(false);
  const summary = createMemo(() => {
    const saved = outcome();
    if (!saved) return;
    const done: Common_SprintTask[] = [];
    const archived: Common_SprintTask[] = [];
    const moved = new Map<string | null, Common_SprintTask[]>();
    for (const task of saved.tasks) {
      const result = outcomeOf(task, saved);
      if (result.kind === "done") done.push(task);
      else if (result.kind === "archived") archived.push(task);
      else {
        const rows = moved.get(result.destination_id);
        if (rows) rows.push(task);
        else moved.set(result.destination_id, [task]);
      }
    }
    const groups = [
      { title: board.columns.done, tasks: done },
      ...[...moved].map(([id, tasks]) => {
        const destination = id
          ? (props.sprints.list().find((item) => item.id === id)?.name ??
            text.missingSprint)
          : board.columns.backlog;
        return { title: text.movedTo(destination), tasks };
      }),
      { title: board.archived, tasks: archived },
    ].filter((group) => group.tasks.length);
    return {
      groups,
      done: done.length,
      total: saved.tasks.length - archived.length,
    };
  });
  const load = async () => {
    setFailed(false);
    try {
      const saved = await props.sprints.actions.get(id);
      if (saved.outcome) setOutcome(saved.outcome);
      else setFailed(true);
    } catch {
      setFailed(true);
    }
  };
  createEffect(
    () => props.ready,
    (ready) => {
      if (ready && !outcome()) void load();
    },
  );

  return (
    <section class="sprint-panel">
      <h4>{text.outcome}</h4>
      <Show when={summary()}>
        {(saved) => (
          <Show
            when={saved().groups.length}
            fallback={<p class="muted">{text.noTasks}</p>}
          >
            <Show when={saved().total}>
              <p class="muted">{text.progress(saved().done, saved().total)}</p>
            </Show>
            <For each={saved().groups}>
              {(group) => (
                <div class="sprint-panel-body">
                  <h5 class="sprint-title" title={group.title}>
                    {group.title}
                  </h5>
                  <SprintTaskRows tasks={group.tasks} />
                </div>
              )}
            </For>
          </Show>
        )}
      </Show>
      <Show when={failed()}>
        <p class="role-error" role="alert">
          {text.outcomeFailed}
        </p>
        <button
          type="button"
          class="quiet"
          disabled={!props.ready}
          onClick={() => void load()}
        >
          {strings.team.retry}
        </button>
      </Show>
      <Show when={props.ready && !outcome() && !failed()}>
        <p class="muted" role="status">
          {strings.team.loading}
        </p>
      </Show>
    </section>
  );
}

export function startSprintError(error: unknown) {
  return sprintErrorReason(error) === "sprint_already_active";
}
