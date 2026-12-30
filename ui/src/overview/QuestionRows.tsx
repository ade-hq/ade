import { For, Show, createMemo, createSignal, createUniqueId } from "solid-js";
import { ChevronDown, QuestionIcon } from "../shell/icons";
import { strings } from "../strings";
import { AnswerForm } from "../team/TaskParts";
import type { TeamSession } from "../team/session";
import { questionOf } from "../team/task-wire";
import type { OwnerQuestion } from "../team/team-source";
import { noAnswer, saysHowLong } from "../waiting/raised";
import { RowText, keepFocus } from "../waiting/WaitingRows";
import { useWaiting } from "../waiting/waiting";
import { ListPreview } from "./parts";

const text = strings.overview.waiting;

/**
 * A question to the owner, as on «Обзор»: the question itself, and under it
 * who asks and who did not answer. A tap shows the whole question there and
 * opens the answer field under it.
 */
function QuestionRow(props: {
  session: TeamSession;
  question: OwnerQuestion;
  open: boolean;
  active?: boolean;
  onToggle: () => void;
  onOpen: (taskId: string) => void;
}) {
  const waiting = useWaiting();
  const open = () => props.open;
  const panelId = createUniqueId();
  const asker = () => props.session.partyName(props.question.from);
  const silent = () => {
    if (waiting?.closedQuestion(props.question.id))
      return strings.team.task.answer.closed;
    const by = props.question.unansweredBy;
    if (!by) return undefined;
    const pm = by.pm && props.session.partyName(by.pm);
    return noAnswer(props.session.partyName(by.asked), pm, by.sentAt);
  };
  const timed = () =>
    !waiting?.closedQuestion(props.question.id) &&
    saysHowLong(props.question.unansweredBy);
  return (
    <li
      class="ov-question"
      data-question={props.question.id}
      data-waiting={props.question.id}
    >
      <button
        type="button"
        class="ov-row ov-waiting-row waiting-row"
        aria-expanded={open() ? "true" : "false"}
        aria-controls={panelId}
        onClick={() => props.onToggle()}
      >
        <QuestionIcon />
        <span class="ov-row-main">
          <RowText
            title={props.question.text}
            whole={open()}
            where={[asker(), silent()]}
            minutes={open() && props.question.minutes}
            timed={timed()}
          />
        </span>
        <span class="ov-row-meta">
          {strings.overview.ago(props.question.minutes)}
        </span>
        <span class="chevron" aria-hidden="true">
          <ChevronDown />
        </span>
      </button>
      <div id={panelId} class="ov-question-body" hidden={!open()}>
        <Show when={open()}>
          <AnswerForm
            session={props.session}
            questionId={props.question.id}
            asker={asker()}
            active={props.active}
            focus
          />
          <Show when={props.question.taskId}>
            {(taskId) => (
              <button
                type="button"
                class="ov-button quiet"
                data-opens={taskId()}
                onClick={() => props.onOpen(taskId())}
              >
                {text.openTask(taskId())}
              </button>
            )}
          </Show>
        </Show>
      </div>
    </li>
  );
}

export function createQuestionRows(
  projectId: () => string,
  questions: () => readonly OwnerQuestion[],
) {
  const waiting = useWaiting();
  // With those that left the list with a draft, newest first as the others.
  return createMemo(() => {
    const rows = [...questions()];
    for (const mail of waiting?.answers.mails() ?? []) {
      if (mail.project_id !== projectId()) continue;
      if (rows.some(({ id }) => id === mail.id)) continue;
      const key = (id: string | null) =>
        waiting?.taskKey(projectId(), id) ?? null;
      const older = rows.findIndex(({ id }) => id < mail.id);
      rows.splice(
        older < 0 ? rows.length : older,
        0,
        questionOf(mail, { key }),
      );
    }
    return rows;
  });
}

export function QuestionRows(props: {
  session: TeamSession | null;
  questions: () => readonly OwnerQuestion[];
  rows: readonly OwnerQuestion[];
  preview?: number;
  active?: boolean;
  focusFallback?: () => HTMLElement | null | undefined;
  onOpen: (taskId: string) => void;
}) {
  const waiting = useWaiting();
  const [opened, setOpened] = createSignal<ReadonlySet<string>>(new Set());
  const toggle = (id: string) =>
    setOpened((known) => {
      const next = new Set(known);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  /**
   * The newest open questions, and beside them what is being answered: a newer
   * question never pushes that out, and it takes no open question's place.
   */
  const previewed = (limit: number) => {
    const newest = new Set(
      props
        .questions()
        .slice(0, limit)
        .map(({ id }) => id),
    );
    return props.rows.filter(
      ({ id }) =>
        newest.has(id) || opened().has(id) || waiting?.answers.has(id),
    );
  };
  let list: HTMLUListElement | undefined;
  let card: HTMLElement | null | undefined;
  const noteFocus = keepFocus(
    () => (list?.isConnected ? list : undefined),
    () => props.rows.map(({ id }) => id),
    () => props.focusFallback?.() ?? card?.querySelector("h3"),
  );

  const render = (
    session: () => TeamSession,
    rows: () => readonly OwnerQuestion[],
    id?: string,
  ) => (
    <ul
      class="ov-rows"
      id={id}
      aria-label={text.questions}
      ref={(element) => (list = element)}
      onFocusIn={(event) => {
        card = event.currentTarget.closest(".ov-card");
        noteFocus(event);
      }}
    >
      <For each={rows()} keyed={(question) => question.id}>
        {(question) => (
          <QuestionRow
            session={session()}
            question={question()}
            open={opened().has(question().id)}
            active={props.active}
            onToggle={() => toggle(question().id)}
            onOpen={props.onOpen}
          />
        )}
      </For>
    </ul>
  );

  return (
    <Show when={props.rows.length > 0 ? props.session : null}>
      {(session) => (
        <Show when={props.preview} fallback={render(session, () => props.rows)}>
          {(initial) => (
            <ListPreview count={props.questions().length} initial={initial()}>
              {(limit, id) => render(session, () => previewed(limit()), id)}
            </ListPreview>
          )}
        </Show>
      )}
    </Show>
  );
}
