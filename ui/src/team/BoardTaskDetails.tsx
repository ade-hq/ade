import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { Common_TaskEvent } from "../ipc/wire.generated";
import { Markdown } from "../output/Markdown";
import { strings } from "../strings";
import {
  assigneeName,
  boardActivityText,
  boardError,
  boardOrder,
  boardStatus,
  pullRequestLabel,
  safePullRequest,
} from "./board";
import { BoardTaskForm } from "./BoardTaskForm";
import { Badge, RichText } from "./parts";
import { createAnswerView } from "../core/parts";
import type { TeamSession } from "./session";
import { stopTone, warningWords } from "./stop";
import { AssigneeAvatar } from "./TaskBoard";
import { createPhone } from "./TaskParts";
import { partyOf } from "./task-wire";
import { isClosed, type Task } from "./team-source";

const text = strings.team.board;

function EventMeta(props: { session: TeamSession; event: Common_TaskEvent }) {
  const author = () =>
    props.event.by.kind === "core"
      ? text.system
      : props.event.by.kind === "cli"
        ? props.event.by.session
        : props.session.partyName(partyOf(props.event.by));
  const when = () =>
    new Intl.DateTimeFormat(strings.locale, {
      dateStyle: "medium",
      timeStyle: "short",
    }).format(new Date(props.event.at));
  return (
    <span class="board-event-meta">
      <span>{author()}</span>
      <time datetime={props.event.at}>{when()}</time>
    </span>
  );
}

export function BoardTaskDetails(props: {
  session: TeamSession;
  task: Task;
  plainDescription: boolean;
  onOpenTask: (key: string, opener: string) => void;
}) {
  const phone = createPhone();
  const [editing, setEditing] = createSignal(false);
  const [confirm, setConfirm] = createSignal(false);
  const [comment, setComment] = createSignal("");
  const [busy, setBusy] = createSignal<
    "archive" | "comment" | "history" | null
  >(null);
  type Operation = NonNullable<ReturnType<typeof busy>>;
  const [error, setError] = createSignal<{
    kind: Operation;
    message: string;
  } | null>(null);
  const [older, setOlder] = createSignal<Common_TaskEvent[]>([]);
  const [olderCursor, setOlderCursor] = createSignal<number | null | undefined>(
    undefined,
  );
  const commentId = createUniqueId();
  const heading = createUniqueId();
  const commentsHeading = createUniqueId();
  const historyHeading = createUniqueId();
  let editButton: HTMLButtonElement | undefined;
  let archiveButton: HTMLButtonElement | undefined;
  let archiveConfirm: HTMLButtonElement | undefined;
  let headingElement: HTMLHeadingElement | undefined;
  const taskId = () => props.task.id;
  const actions = () => props.session.board;
  const editable = () => actions() && !props.task.board?.archived_at;
  const pr = () => safePullRequest(props.task.board?.pull_request_url);
  const parent = () =>
    props.session.team.tasks.find(
      (task) => task.recordId && task.recordId === props.task.parentId,
    );
  const children = createMemo(() =>
    props.session.team.tasks
      .filter(
        (task) => props.task.recordId && task.parentId === props.task.recordId,
      )
      .sort(boardOrder),
  );
  const events = createMemo(() => {
    const bySequence = new Map<number, Common_TaskEvent>();
    for (const event of [...older(), ...(props.task.activity ?? [])])
      bySequence.set(event.n, event);
    return [...bySequence.values()].sort((a, b) => b.n - a.n);
  });
  const comments = createMemo(() =>
    events().filter((event) => Boolean(event.data.comment)),
  );
  const history = createMemo(() =>
    events().filter((event) => !event.data.comment),
  );
  /**
   * The row of the stop or the warning that still stands: nobody must act on
   * the older ones.
   */
  const standing = createMemo(() => {
    const { holderEnded, holderStop, holderWarning } = props.task;
    if (!holderEnded)
      return warningWords(holderWarning, 0)
        ? history().find(
            ({ data }) => data.worker_warning?.at === holderWarning?.at,
          )
        : undefined;
    return history().find(
      ({ kind, data }) =>
        kind === "worker_ended" &&
        (!holderStop?.at || data.worker_ended?.at === holderStop.at),
    );
  });
  const toneOf = (event: Common_TaskEvent) =>
    standing() !== event
      ? undefined
      : event.kind === "worker_warned"
        ? "warn"
        : stopTone(event.data.worker_ended ?? null);
  const next = () => {
    const cursor = olderCursor();
    return cursor === undefined ? props.task.olderActivity : cursor;
  };

  const run = async (kind: Operation, operation: () => Promise<void>) => {
    if (busy()) return;
    setBusy(kind);
    setError(null);
    try {
      await operation();
    } catch (error) {
      setError({
        kind,
        message: kind === "history" ? text.historyFailed : boardError(error),
      });
    } finally {
      setBusy(null);
    }
  };
  const answer = createAnswerView(error, () => busy() !== null);
  const operationError = (kind: Operation) => (
    <Show when={error()?.kind === kind && error()?.message}>
      {(message) => (
        <p class="role-error press-answer" role="alert" ref={answer.place}>
          {message()}
        </p>
      )}
    </Show>
  );

  const leaveForm = () => {
    setEditing(false);
    onSettled(() => editButton?.focus());
  };
  const openTask = (task: Task, relation: string) => (
    <button
      type="button"
      class="team-link"
      data-opener={`board:${relation}:${task.id}`}
      onClick={() => props.onOpenTask(task.id, `board:${relation}:${task.id}`)}
    >
      <span class="task-id" translate="no">
        {task.id}
      </span>{" "}
      {task.title}
    </button>
  );
  const sendComment = () => {
    const link = actions();
    const body = comment().trim();
    if (!link || !body) return;
    void run("comment", async () => {
      await link.comment(taskId(), body);
      setComment("");
    });
  };
  const archive = () => {
    const link = actions();
    if (!link) return;
    void run("archive", async () => {
      await link.archive(taskId());
      setConfirm(false);
      onSettled(() => headingElement?.focus());
    });
  };
  const historyPage = () => {
    const link = actions();
    const before = next();
    if (!link || before == null) return;
    void run("history", async () => {
      const page = await link.history(taskId(), before);
      setOlder((old) => [...old, ...page.events]);
      setOlderCursor(page.next);
    });
  };

  return (
    <div class="board-details">
      <section class="board-detail-card" aria-labelledby={heading}>
        <div class="board-detail-head">
          <h4
            id={heading}
            tabindex="-1"
            ref={(element) => (headingElement = element)}
          >
            {text.board}
          </h4>
          <Show when={props.task.board?.archived_at}>
            <Badge tone="muted">{text.archived}</Badge>
          </Show>
          <Show when={editable() && !editing()}>
            <div class="board-detail-actions">
              <Show when={!isClosed(props.task) && !props.task.partial}>
                <button
                  type="button"
                  class="quiet"
                  ref={(element) => (editButton = element)}
                  onClick={() => {
                    setConfirm(false);
                    if (error()?.kind === "archive") setError(null);
                    setEditing(true);
                  }}
                >
                  {text.edit}
                </button>
              </Show>
              <button
                type="button"
                class="quiet"
                ref={(element) => (archiveButton = element)}
                aria-expanded={confirm() ? "true" : "false"}
                onClick={() => {
                  setConfirm(true);
                  onSettled(() => archiveConfirm?.focus());
                }}
              >
                {text.archive}
              </button>
            </div>
          </Show>
        </div>
        <Show when={confirm() && editable()}>
          <div class="board-archive-confirm">
            <p>{text.archivePrompt}</p>
            <div class="approval-actions">
              <button
                type="button"
                class="primary"
                data-danger=""
                disabled={busy() !== null}
                ref={(element) => (archiveConfirm = element)}
                onClick={archive}
              >
                {text.confirmArchive}
              </button>
              <button
                type="button"
                class="quiet"
                disabled={busy() !== null}
                onClick={() => {
                  setConfirm(false);
                  if (error()?.kind === "archive") setError(null);
                  onSettled(() => archiveButton?.focus());
                }}
              >
                {text.cancel}
              </button>
            </div>
            {operationError("archive")}
          </div>
        </Show>
        <Show
          when={editing()}
          fallback={
            <>
              <dl class="board-detail-facts">
                <div>
                  <dt>{text.status}</dt>
                  <dd>{text.columns[boardStatus(props.task)]}</dd>
                </div>
                <div>
                  <dt>{text.boardAssignees}</dt>
                  <dd>
                    <Show
                      when={props.task.board?.assignees.length}
                      fallback={
                        <span class="muted">{text.noBoardAssignees}</span>
                      }
                    >
                      <ul class="board-name-list">
                        <For each={props.task.board?.assignees ?? []}>
                          {(person) => (
                            <li>
                              <AssigneeAvatar
                                session={props.session}
                                person={person}
                              />
                              <span>{assigneeName(props.session, person)}</span>
                            </li>
                          )}
                        </For>
                      </ul>
                    </Show>
                  </dd>
                </div>
                <div>
                  <dt>{text.labels}</dt>
                  <dd class="board-chips">
                    <Show
                      when={props.task.board?.labels.length}
                      fallback={<span class="muted">{text.none}</span>}
                    >
                      <For each={props.task.board?.labels ?? []}>
                        {(label) => <Badge tone="muted">{label}</Badge>}
                      </For>
                    </Show>
                  </dd>
                </div>
                <Show when={parent()}>
                  {(task) => (
                    <div>
                      <dt>{text.parent}</dt>
                      <dd>{openTask(task(), "parent")}</dd>
                    </div>
                  )}
                </Show>
                <Show when={pr()}>
                  {(link) => (
                    <div>
                      <dt>{text.pr}</dt>
                      <dd>
                        <a
                          href={link()}
                          class="team-link"
                          target="_blank"
                          rel="noreferrer"
                        >
                          {pullRequestLabel(link())}
                        </a>
                      </dd>
                    </div>
                  )}
                </Show>
              </dl>
              <Show when={props.plainDescription && props.task.request?.body}>
                {(body) => (
                  <div class="board-description">
                    <h5>{text.description}</h5>
                    <Markdown body={body()} phone={phone()} heading={6} />
                  </div>
                )}
              </Show>
              <Show when={children().length}>
                <div class="board-subtasks">
                  <h5>{text.subtasks}</h5>
                  <ol>
                    <For each={children()}>
                      {(task) => (
                        <li>
                          {openTask(task, "child")}{" "}
                          <Badge tone="muted">
                            {text.columns[boardStatus(task)]}
                          </Badge>
                          <Show when={task.board?.archived_at}>
                            <Badge tone="muted">{text.taskArchived}</Badge>
                          </Show>
                        </li>
                      )}
                    </For>
                  </ol>
                </div>
              </Show>
            </>
          }
        >
          <BoardTaskForm
            session={props.session}
            task={props.task}
            onCancel={leaveForm}
            onSaved={leaveForm}
          />
        </Show>
      </section>

      <section class="board-detail-card" aria-labelledby={commentsHeading}>
        <h4 id={commentsHeading}>{text.comments}</h4>
        <Show
          when={comments().length}
          fallback={<p class="muted">{text.noComments}</p>}
        >
          <ol class="board-events">
            <For each={comments()}>
              {(event) => (
                <li>
                  <EventMeta session={props.session} event={event} />
                  <p class="board-comment">
                    <RichText text={event.data.comment ?? ""} />
                  </p>
                </li>
              )}
            </For>
          </ol>
        </Show>
        <Show when={actions()}>
          <form
            class="board-form"
            onSubmit={(event) => {
              event.preventDefault();
              sendComment();
            }}
          >
            <label for={commentId}>{text.comment}</label>
            <textarea
              class="role-input"
              id={commentId}
              rows={2}
              maxlength={16384}
              value={comment()}
              readonly={busy() === "comment"}
              onInput={(event) => setComment(event.currentTarget.value)}
            />
            <button
              type="submit"
              class="quiet"
              disabled={busy() !== null || !comment().trim()}
            >
              {text.post}
            </button>
            {operationError("comment")}
          </form>
        </Show>
      </section>
      <section class="board-detail-card" aria-labelledby={historyHeading}>
        <h4 id={historyHeading}>{text.activity}</h4>
        <Show
          when={props.task.activity !== undefined || props.task.partial}
          fallback={<p class="muted">{text.historyFailed}</p>}
        >
          <ol class="board-events">
            <For each={history()}>
              {(event) => (
                <li>
                  <EventMeta session={props.session} event={event} />
                  <p class="stop-words" data-tone={toneOf(event)}>
                    {boardActivityText(event)}
                  </p>
                </li>
              )}
            </For>
          </ol>
        </Show>
        <Show when={next() != null}>
          <button
            type="button"
            class="quiet"
            onClick={historyPage}
            disabled={busy() !== null}
          >
            {text.older}
          </button>
        </Show>
        {operationError("history")}
      </section>
    </div>
  );
}
