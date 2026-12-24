import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  untrack,
} from "solid-js";
import { newOpId } from "../ipc/client";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import {
  assigneeKey,
  assigneeName,
  boardAssignees,
  boardDraft,
  boardEditPatch,
  boardError,
  boardLabels,
  columns,
  type Assignee,
  type BoardDraft,
  type BoardStatus,
} from "./board";
import { TeamBack } from "./parts";
import { createAnswerView } from "../core/parts";
import { isChanged, keepNewTask, keptNewTask, type Unsaved } from "./kept-task";
import type { TeamSession } from "./session";
import { completedSprintForDoneTask, sprintOptions } from "./sprints";
import { isClosed, type Task } from "./team-source";

const text = strings.team.board;

/** By task id, "" for a new one. The session outlives the page. */
const unsaved = new WeakMap<TeamSession, Map<string, Unsaved>>();

function unsavedOf(session: TeamSession) {
  let forms = unsaved.get(session);
  if (!forms) unsaved.set(session, (forms = new Map()));
  return forms;
}

export function BoardTaskForm(props: {
  session: TeamSession;
  task?: Task;
  /** The project of a new task, whose text also outlives a page loaded again. */
  newIn?: string;
  sprintId?: string;
  onCancel: () => void;
  onSaved: (key: string) => void;
}) {
  const original = props.task;
  const forms = unsavedOf(props.session);
  const formKey = original?.id ?? "";
  const newIn = untrack(() => props.newIn);
  const keep = (now: Unsaved | undefined, open: boolean) => {
    if (newIn !== undefined) keepNewTask(newIn, now, open);
  };
  const left =
    forms.get(formKey) ??
    (newIn === undefined ? undefined : keptNewTask(newIn));
  // An edit goes on from the task it began with, so it sends its own changes.
  const initial = left?.initial ?? boardDraft(original);
  const start = left?.draft ?? {
    ...initial,
    sprint: original ? initial.sprint : (props.sprintId ?? ""),
  };
  const [title, setTitle] = createSignal(start.title);
  const [body, setBody] = createSignal(start.body);
  const [status, setStatus] = createSignal<BoardStatus>(start.status);
  const [labels, setLabels] = createSignal(start.labels);
  const [parent, setParent] = createSignal(start.parent);
  const [pullRequest, setPullRequest] = createSignal(start.pullRequest);
  const sprints = props.session.sprints;
  const sprintText = strings.team.sprint;
  let sprintChosen = left?.sprintChosen ?? false;
  const [sprint, setSprint] = createSignal(
    // A new task goes to the sprint it is opened in now.
    (!original && !sprintChosen && props.sprintId) || start.sprint,
  );
  const completedSprint = () => completedSprintForDoneTask(sprints, props.task);
  const [assignees, setAssignees] = createSignal<Assignee[]>([
    ...start.assignees,
  ]);
  const [person, setPerson] = createSignal(left?.person ?? "");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const answer = createAnswerView(error, busy);
  let finished = false;
  const finish = () => {
    finished = true;
    forms.delete(formKey);
    keep(undefined, false);
  };
  const typed = (): Unsaved | undefined => {
    const draft: BoardDraft = {
      title: title(),
      body: body(),
      status: status(),
      labels: labels(),
      parent: parent(),
      pullRequest: pullRequest(),
      sprint: sprint(),
      assignees: assignees(),
    };
    const changed =
      newIn === undefined
        ? (["title", "body", "labels", "pullRequest"] as const).some(
            (field) => draft[field] !== initial[field],
          )
        : isChanged(draft, {
            ...initial,
            // The sprint that the form was opened in is nobody's choice.
            sprint: sprintChosen ? (props.sprintId ?? "") : draft.sprint,
          });
    return person().trim() || changed
      ? { initial, draft, person: person(), sprintChosen }
      : undefined;
  };
  createEffect(typed, (now) => keep(now, true));
  onCleanup(() => {
    if (finished) return;
    const now = untrack(typed);
    if (now) forms.set(formKey, now);
    else forms.delete(formKey);
    keep(now, false);
  });
  const ids = {
    title: createUniqueId(),
    body: createUniqueId(),
    status: createUniqueId(),
    labels: createUniqueId(),
    parent: createUniqueId(),
    pr: createUniqueId(),
    sprint: createUniqueId(),
    assignee: createUniqueId(),
    person: createUniqueId(),
  };
  let titleField: HTMLInputElement | undefined;
  onSettled(() => titleField?.focus());
  const selected = createMemo(() => new Set(assignees().map(assigneeKey)));
  const options = createMemo(() => {
    const roles: Assignee[] = (props.session.team.boardRoles ?? []).map(
      (id) => ({ kind: "role", id }),
    );
    return [
      ...roles,
      ...boardAssignees(props.session.team.tasks).filter(
        (person) => person.kind === "person",
      ),
    ].sort((a, b) =>
      assigneeName(props.session, a).localeCompare(
        assigneeName(props.session, b),
        strings.locale,
      ),
    );
  });
  const parents = createMemo(() =>
    props.session.team.tasks.filter(
      (task) =>
        task.recordId &&
        task.id !== original?.id &&
        (task.recordId === initial.parent ||
          (!task.board?.archived_at && !isClosed(task))),
    ),
  );
  const addPerson = () => {
    const name = person().trim();
    if (!name || assignees().length >= 32) return;
    setAssignees((old) => [...old, { kind: "person", id: newOpId(), name }]);
    setPerson("");
  };
  const save = async () => {
    const actions = props.session.board;
    if (!actions || !title().trim() || busy()) return;
    setBusy(true);
    setError("");
    try {
      if (!original) {
        const link = pullRequest().trim();
        const key = await actions.create({
          title: title().trim(),
          body: body(),
          parent_id: parent() || undefined,
          board: {
            status: status(),
            labels: boardLabels(labels()),
            assignees: assignees(),
            ...(sprint() ? { sprint_id: sprint() } : {}),
            ...(link ? { pull_request_url: link } : {}),
          },
        });
        finish();
        props.onSaved(key);
        return;
      }
      const patch = boardEditPatch(initial, {
        title: title(),
        body: body(),
        parent: parent(),
        status: status(),
        labels: labels(),
        pullRequest: pullRequest(),
        sprint: completedSprint() ? initial.sprint : sprint(),
        assignees: assignees(),
      });
      if (Object.keys(patch).length) await actions.update(original.id, patch);
      finish();
      props.onSaved(original.id);
    } catch (error) {
      setError(boardError(error));
      if (sprint() !== initial.sprint) void sprints?.refresh();
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      class="board-form"
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <fieldset class="role-field" disabled={busy()}>
        <div class="role-field">
          <label for={ids.title}>{text.title}</label>
          <input
            class="role-input"
            id={ids.title}
            ref={(element) => (titleField = element)}
            value={title()}
            onInput={(event) => setTitle(event.currentTarget.value)}
            required
            maxlength={200}
          />
        </div>
        <div class="role-field">
          <label for={ids.body}>{text.description}</label>
          <textarea
            class="role-input"
            id={ids.body}
            rows={4}
            maxlength={65536}
            value={body()}
            onInput={(event) => setBody(event.currentTarget.value)}
          />
        </div>
        <div class="board-form-pair">
          <div class="role-field">
            <label for={ids.status}>{text.status}</label>
            <Dropdown<BoardStatus>
              id={ids.status}
              label={text.status}
              value={status()}
              disabled={busy()}
              onChange={setStatus}
              options={columns.map((column) => ({
                value: column,
                label: text.columns[column],
              }))}
            />
          </div>
          <div class="role-field">
            <label for={ids.parent}>{text.parent}</label>
            <Dropdown
              id={ids.parent}
              label={text.parent}
              value={parent()}
              disabled={busy()}
              onChange={setParent}
              options={[
                { value: "", label: text.noParent },
                ...parents().flatMap((task) =>
                  task.recordId
                    ? [
                        {
                          value: task.recordId,
                          label: `${task.id} ${task.title}`,
                        },
                      ]
                    : [],
                ),
              ]}
            />
          </div>
        </div>
        <Show
          when={
            sprints &&
            (sprints.assignable().length || sprint() || completedSprint())
          }
        >
          <div class="role-field">
            <label for={ids.sprint}>{sprintText.picker}</label>
            <Show
              when={completedSprint()}
              fallback={
                <Dropdown
                  id={ids.sprint}
                  label={sprintText.picker}
                  class="sprint-options"
                  value={sprint()}
                  disabled={busy()}
                  onChange={(id) => {
                    sprintChosen = true;
                    setSprint(id);
                  }}
                  options={[
                    { value: "", label: sprintText.unassigned },
                    ...sprintOptions(sprints?.assignable() ?? []),
                    ...(sprint() &&
                    !sprints?.assignable().some((item) => item.id === sprint())
                      ? [
                          {
                            value: sprint(),
                            label:
                              sprints
                                ?.list()
                                .find((item) => item.id === sprint())?.name ??
                              sprintText.missingSprint,
                            disabled: true,
                          },
                        ]
                      : []),
                  ]}
                />
              }
            >
              {(sprint) => (
                <input
                  id={ids.sprint}
                  class="role-input"
                  value={sprint().name}
                  readonly
                />
              )}
            </Show>
          </div>
        </Show>
        <div class="role-field">
          <label for={ids.assignee}>{text.assignees}</label>
          <Show when={assignees().length}>
            <ul class="board-assignee-list">
              <For each={assignees()}>
                {(assignee) => (
                  <li>
                    <span>{assigneeName(props.session, assignee)}</span>
                    <button
                      type="button"
                      class="quiet board-remove"
                      aria-label={text.removeAssignee(
                        assigneeName(props.session, assignee),
                      )}
                      onClick={() =>
                        setAssignees((old) =>
                          old.filter(
                            (person) =>
                              assigneeKey(person) !== assigneeKey(assignee),
                          ),
                        )
                      }
                    >
                      <span aria-hidden="true">×</span>
                    </button>
                  </li>
                )}
              </For>
            </ul>
          </Show>
          <Show when={options().length}>
            <Dropdown
              id={ids.assignee}
              label={text.assignees}
              value=""
              disabled={busy() || assignees().length >= 32}
              onChange={(key) => {
                const option = options().find(
                  (item) => assigneeKey(item) === key,
                );
                if (
                  option &&
                  !selected().has(assigneeKey(option)) &&
                  assignees().length < 32
                )
                  setAssignees((old) => [...old, option]);
              }}
              options={[
                { value: "", label: text.chooseAssignee },
                ...options().map((assignee) => ({
                  value: assigneeKey(assignee),
                  label: assigneeName(props.session, assignee),
                  disabled: selected().has(assigneeKey(assignee)),
                })),
              ]}
            />
          </Show>
          <div class="board-add-person">
            <input
              class="role-input"
              id={ids.person}
              aria-label={text.personName}
              placeholder={text.personName}
              value={person()}
              onInput={(event) => setPerson(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key !== "Enter") return;
                event.preventDefault();
                addPerson();
              }}
              maxlength={80}
              disabled={assignees().length >= 32}
            />
            <button
              class="quiet"
              type="button"
              onClick={addPerson}
              disabled={!person().trim() || assignees().length >= 32}
            >
              {text.addPerson}
            </button>
          </div>
        </div>
        <div class="board-form-pair">
          <div class="role-field">
            <label for={ids.labels}>{text.labels}</label>
            <textarea
              id={ids.labels}
              class="role-input"
              rows={2}
              placeholder={text.labelsHint}
              value={labels()}
              onInput={(event) => setLabels(event.currentTarget.value)}
            />
          </div>
          <div class="role-field">
            <label for={ids.pr}>{text.prLink}</label>
            <input
              id={ids.pr}
              class="role-input"
              type="url"
              maxlength={2048}
              value={pullRequest()}
              onInput={(event) => setPullRequest(event.currentTarget.value)}
            />
          </div>
        </div>
      </fieldset>
      <div class="approval-actions">
        <button
          type="submit"
          class="primary"
          disabled={busy() || !title().trim()}
        >
          {text.save}
        </button>
        <button
          type="button"
          class="quiet"
          disabled={busy()}
          onClick={() => {
            finish();
            props.onCancel();
          }}
        >
          {text.cancel}
        </button>
      </div>
      <Show when={error()}>
        {(message) => (
          <p class="role-error press-answer" role="alert" ref={answer.place}>
            {message()}
          </p>
        )}
      </Show>
    </form>
  );
}

export function NewBoardTask(props: {
  session: TeamSession;
  projectId: string;
  sprintId?: string;
  backLabel: string;
  onBack: () => void;
  onCreated: (key: string) => void;
}) {
  return (
    <div class="team-view board-create">
      <TeamBack label={props.backLabel} onBack={props.onBack} />
      <header class="team-view-head">
        <h3 tabindex="-1" data-view-title>
          {text.newTask}
        </h3>
      </header>
      <BoardTaskForm
        session={props.session}
        newIn={props.projectId}
        sprintId={props.sprintId}
        onCancel={props.onBack}
        onSaved={props.onCreated}
      />
    </div>
  );
}
