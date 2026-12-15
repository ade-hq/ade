import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import { newOpId } from "../ipc/client";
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
  type BoardStatus,
} from "./board";
import { TeamBack } from "./parts";
import type { TeamSession } from "./session";
import { isClosed, type Task } from "./team-source";

const text = strings.team.board;

export function BoardTaskForm(props: {
  session: TeamSession;
  task?: Task;
  onCancel: () => void;
  onSaved: (key: string) => void;
}) {
  const original = props.task;
  const initial = boardDraft(original);
  const [title, setTitle] = createSignal(initial.title);
  const [body, setBody] = createSignal(initial.body);
  const [status, setStatus] = createSignal<BoardStatus>(initial.status);
  const [labels, setLabels] = createSignal(initial.labels);
  const [parent, setParent] = createSignal(initial.parent);
  const [pullRequest, setPullRequest] = createSignal(initial.pullRequest);
  const [assignees, setAssignees] = createSignal<Assignee[]>([
    ...initial.assignees,
  ]);
  const [person, setPerson] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const ids = {
    title: createUniqueId(),
    body: createUniqueId(),
    status: createUniqueId(),
    labels: createUniqueId(),
    parent: createUniqueId(),
    pr: createUniqueId(),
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
            ...(link ? { pull_request_url: link } : {}),
          },
        });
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
        assignees: assignees(),
      });
      if (Object.keys(patch).length) await actions.update(original.id, patch);
      props.onSaved(original.id);
    } catch (error) {
      setError(boardError(error));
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
            <select
              class="role-input"
              id={ids.status}
              value={status()}
              onChange={(event) => {
                const column = columns.find(
                  (column) => column === event.currentTarget.value,
                );
                if (column) setStatus(column);
              }}
            >
              <For each={columns}>
                {(column) => (
                  <option value={column}>{text.columns[column]}</option>
                )}
              </For>
            </select>
          </div>
          <div class="role-field">
            <label for={ids.parent}>{text.parent}</label>
            <select
              class="role-input"
              id={ids.parent}
              value={parent()}
              onChange={(event) => setParent(event.currentTarget.value)}
            >
              <option value="">{text.noParent}</option>
              <For each={parents()}>
                {(task) => (
                  <option value={task.recordId}>
                    {task.id} {task.title}
                  </option>
                )}
              </For>
            </select>
          </div>
        </div>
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
            <select
              class="role-input"
              id={ids.assignee}
              aria-label={text.assignees}
              disabled={assignees().length >= 32}
              onChange={(event) => {
                const option = options().find(
                  (item) => assigneeKey(item) === event.currentTarget.value,
                );
                if (
                  option &&
                  !selected().has(assigneeKey(option)) &&
                  assignees().length < 32
                )
                  setAssignees((old) => [...old, option]);
                event.currentTarget.value = "";
              }}
            >
              <option value="">{text.chooseAssignee}</option>
              <For each={options()}>
                {(assignee) => (
                  <option
                    value={assigneeKey(assignee)}
                    disabled={selected().has(assigneeKey(assignee))}
                  >
                    {assigneeName(props.session, assignee)}
                  </option>
                )}
              </For>
            </select>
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
      <Show when={error()}>
        {(message) => (
          <p class="role-error" role="alert">
            {message()}
          </p>
        )}
      </Show>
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
          onClick={props.onCancel}
        >
          {text.cancel}
        </button>
      </div>
    </form>
  );
}

export function NewBoardTask(props: {
  session: TeamSession;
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
        onCancel={props.onBack}
        onSaved={props.onCreated}
      />
    </div>
  );
}
