// The parts of a task's view that S3-T6 adds or fills from the task journal
// (tasks.md 9.2): the request, the messages with their delivery and the
// answer field, the review rounds with the lead's checks and the findings,
// every attempt of the required checks, the nine merge items, the close
// record, and what the owner can do: answer, write, recall, close, reopen.
// On a phone each part folds to one line (`TaskPart`).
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
import type { JSX } from "@solidjs/web";
import { revealQuietly } from "../actions/arrival";
import { ChevronDown } from "../components/icons";
import { ErrorMessage, createAnswerView, useCore } from "../core/parts";
import { CoreNotReady } from "../data/core-source";
import { isRendered } from "../format";
import type { Common_TaskReviewHold } from "../ipc/wire.generated";
import { Markdown } from "../output/Markdown";
import { useNotice } from "../shell/notice";
import { PHONE_QUERY } from "../shell/phone";
import { createAnswerDrafts } from "../waiting/answer-drafts";
import { heldDispatchWait, undatedLimitWait } from "../waiting/agent-wait";
import { useWaiting } from "../waiting/waiting";
import { strings } from "../strings";
import { followAnswer } from "./answer-way";
import { createHeldAnswer } from "./held-answer";
import { HeldAnswerLine } from "./HeldAnswerLine";
import { showWithButton } from "./line-view";
import { PartyLink } from "./PartyLink";
import { Badge, KeyText, RichText, type Tone } from "./parts";
import type { TeamSession } from "./session";
import { partyOf, withoutChecks } from "./task-wire";
import type {
  CheckAttempt,
  TaskCheckStatus,
  CloseField,
  CloseRecord,
  Coverage,
  FindingRecord,
  FixCheck,
  Merge,
  MergeItem,
  ReviewLog,
  ReviewRound,
  Task,
  TaskMessage,
  TaskOutcome,
} from "./team-source";

const text = strings.team;
const detail = text.task;

/**
 * A message of the task a search opened (ADE-281). Each opening is a new
 * object, so the same message opened again is shown again.
 */
export interface MessageAsk {
  id: string;
  arrival?: {
    quiet: boolean;
    active(): boolean;
    finish(): void;
  };
}

/** A phone's width: the task's parts fold to a line each. */
export function createPhone(): () => boolean {
  const media = window.matchMedia(PHONE_QUERY);
  const [phone, setPhone] = createSignal(media.matches);
  const change = () => setPhone(media.matches);
  media.addEventListener("change", change);
  onCleanup(() => media.removeEventListener("change", change));
  return phone;
}

/**
 * A part of the task: a card beside the others on a wide window, and on a
 * phone a line with its summary that opens in place.
 */
export function TaskPart(props: {
  phone: boolean;
  class: string;
  title: string;
  /** The summary under the heading on a phone. */
  summary: string;
  /** Wrap the summary and show it only while the part is folded. */
  foldedSummary?: boolean;
  badge?: { tone: Tone; label: string } | null;
  /** Open at first on a phone. */
  open: boolean;
  /** Each new value opens the part, folded or not. */
  reveal?: MessageAsk;
  children: JSX.Element;
}) {
  const titleId = createUniqueId();
  const bodyId = createUniqueId();
  const [open, setOpen] = createSignal(props.open);
  createEffect(
    () => props.reveal,
    (ask) => {
      if (ask) setOpen(true);
    },
  );
  return (
    <section
      class={["team-card task-part", props.class]}
      data-part={props.class}
      data-folded={props.phone && !open() ? "" : undefined}
      aria-labelledby={titleId}
    >
      <Show
        when={props.phone}
        fallback={
          <div class="team-card-head">
            <h4 id={titleId}>{props.title}</h4>
            <Show when={props.badge}>
              {(badge) => <Badge tone={badge().tone}>{badge().label}</Badge>}
            </Show>
          </div>
        }
      >
        <h4 class="task-part-head">
          <button
            type="button"
            class="task-part-toggle"
            aria-expanded={open() ? "true" : "false"}
            aria-controls={bodyId}
            onClick={() => setOpen((value) => !value)}
          >
            <span class="task-part-name" id={titleId}>
              {props.title}
            </span>
            <Show when={!props.foldedSummary || !open()}>
              <span
                class="task-part-summary"
                data-wrap={props.foldedSummary ? "" : undefined}
              >
                {props.summary}
              </span>
            </Show>
            <span class="chevron" aria-hidden="true">
              <ChevronDown />
            </span>
          </button>
        </h4>
      </Show>
      <div id={bodyId} class="task-part-body" hidden={props.phone && !open()}>
        {props.children}
      </div>
    </section>
  );
}

// ------------------------------------------------------------ the request

export function RequestBody(props: { task: Task }) {
  const [whole, setWhole] = createSignal(false);
  const bodyId = createUniqueId();
  const request = () => props.task.request;
  const long = () => (request()?.body.length ?? 0) > 600;
  return (
    <Show when={request()} fallback={<p class="muted">{detail.requestNone}</p>}>
      {(asked) => (
        <>
          <Show when={asked().words.length > 0}>
            <h5 class="team-subhead">{detail.words}</h5>
            <ul class="request-words" aria-label={detail.words}>
              <For each={asked().words}>
                {(word) => (
                  <li class="request-word">
                    <blockquote class="request-quote">
                      <RichText text={word.text} />
                    </blockquote>
                    <p class="muted request-said">
                      {detail.said(word.at, word.source)}
                    </p>
                  </li>
                )}
              </For>
            </ul>
          </Show>
          <h5 class="team-subhead">{detail.brief}</h5>
          <Show
            when={asked().body.trim()}
            fallback={<p class="muted">{detail.briefNone}</p>}
          >
            <div
              id={bodyId}
              class="request-brief"
              data-clipped={long() && !whole() ? "" : undefined}
            >
              <RichText text={asked().body} />
            </div>
            <Show when={long()}>
              <button
                type="button"
                class="quiet team-more"
                aria-expanded={whole() ? "true" : "false"}
                aria-controls={bodyId}
                onClick={() => setWhole((value) => !value)}
              >
                {whole() ? detail.briefLess : detail.briefMore}
              </button>
            </Show>
          </Show>
        </>
      )}
    </Show>
  );
}

// ------------------------------------------------------------ messages

/** «ждёт паузы агента», «доставлено», «не дошло». */
export function deliveryLabel(message: TaskMessage): string | null {
  const delivery = message.delivery;
  if (!delivery) return null;
  if (delivery.state === "queued") {
    const kept = delivery.kept;
    if (kept === "key_sign_in") return detail.delivery.queued.waiting;
    return kept
      ? detail.delivery.kept[kept]
      : detail.delivery.queued[delivery.reach];
  }
  return detail.delivery[delivery.state];
}

const deliveryTone: Record<
  NonNullable<TaskMessage["delivery"]>["state"],
  Tone
> = {
  queued: "warn",
  delivered: "accent",
  acked: "ok",
  failed: "danger",
};

/** The owner's answer to a question, under it or in «Ждёт вас». */
export function AnswerForm(props: {
  session: Pick<TeamSession, "answer" | "questionMail">;
  questionId: string;
  asker: string;
  /** Move focus into the field once shown. */
  focus?: boolean;
  /** Read the shared draft again when a kept panel is shown. */
  active?: boolean;
}) {
  const notice = useNotice();
  const waiting = useWaiting();
  // The window's, so that another field of this question knows them as well.
  const answers = waiting?.answers ?? createAnswerDrafts();
  // What is typed can no longer be the answer, only a note.
  const closed = () => waiting?.closedQuestion(props.questionId) ?? false;
  const fieldId = createUniqueId();
  const sending = () => answers.sending(props.questionId);
  // Another field of the question shows the refusal too: only the one that sent it scrolls.
  const answer = createAnswerView(
    () => answers.failure(props.questionId),
    sending,
    { marked: true },
  );
  const question = () =>
    props.session.questionMail(props.questionId) ??
    answers.mail(props.questionId);
  const askerTab = () => {
    const mail = question();
    return mail?.from.kind === "role"
      ? waiting?.roleTab(mail.project_id, mail.from.role_id)
      : undefined;
  };
  // A note begins nothing that the person has to be told of here.
  const held = createHeldAnswer(() => (closed() ? undefined : askerTab()));
  const lineId = createUniqueId();
  let field: HTMLTextAreaElement | undefined;
  let sends: HTMLButtonElement | undefined;
  onSettled(() => {
    if (props.focus) field?.focus();
  });
  createEffect(
    () => [sending(), props.active],
    () => {
      if (!field) return;
      const text = answers.text(props.questionId);
      if (field.value !== text) field.value = text;
    },
  );
  /** `shown`: the line that the person had read. */
  const send = async (shown: string | undefined) => {
    // Another page may be open by the time the core has answered.
    const { questionId, session, asker } = props;
    const mail = session.questionMail(questionId) ?? answers.mail(questionId);
    const asked = question();
    const way = followAnswer({
      client: () => waiting?.client(),
      tab: () =>
        asked?.from.kind === "role"
          ? waiting?.roleTab(asked.project_id, asked.from.role_id)
          : undefined,
      isIt: (mail) =>
        mail.from.kind === "owner" && mail.reply_to === questionId,
      notice,
    });
    answer.pressed();
    const kept = await answers.send(
      questionId,
      field?.value ?? "",
      async (body) =>
        (await session.answer(questionId, body, shown)) ??
        (await waiting?.answerDraft(questionId, body, shown)),
      closed(),
    );
    if (kept && typeof kept === "object") {
      way.waits(kept);
      return;
    }
    way.ends();
    if (kept === "noted")
      notice.say(
        mail?.task_id === null
          ? detail.answer.notedWithoutTask
          : detail.answer.noted,
      );
    else if (kept) notice.say(detail.answer.sent(asker));
  };
  return (
    <form
      class="composer answer-form"
      data-closed={closed() ? "" : undefined}
      onSubmit={(event) => {
        event.preventDefault();
        void send(held.shown());
      }}
    >
      <label for={fieldId} class="composer-label">
        <KeyText text={detail.answer.label(props.asker)} />
      </label>
      {/* Above the field: a phone's keyboard covers what stands below it. */}
      <HeldAnswerLine id={lineId} held={held} />
      <div class="composer-row">
        <textarea
          id={fieldId}
          rows="2"
          data-answer={props.questionId}
          ref={(element) => {
            field = element;
            element.value = answers.text(props.questionId);
          }}
          onInput={(event) => {
            answers.write(props.questionId, event.currentTarget.value, () =>
              props.session.questionMail(props.questionId),
            );
            if (held.line()) showWithButton(lineId, sends);
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
              event.preventDefault();
              void send(held.seen());
            }
          }}
        />
        <button
          ref={(element) => {
            sends = element;
            held.pressedBy(element);
          }}
          type="submit"
          disabled={sending()}
          aria-describedby={held.line() ? lineId : undefined}
        >
          {closed() ? detail.answer.keep : detail.answer.send}
        </button>
      </div>
      <Show when={answers.failure(props.questionId)}>
        {(failure) => (
          <ErrorMessage error={failure().cause} place={answer.place} />
        )}
      </Show>
    </form>
  );
}

function ThreadItem(props: {
  session: TeamSession;
  message: TaskMessage;
  /** The message a search opened. */
  found: boolean;
}) {
  const waiting = useWaiting();
  const core = useCore();
  const label = () => {
    if (core && props.message.delivery?.state === "queued") {
      const { to } = props.message;
      for (const { id } of core.cachedProjects() ?? []) {
        const recipient = core
          .terminals(id)
          ?.find((tab) => tab.agent?.role_id === to);
        if (
          recipient?.agent &&
          (undatedLimitWait(recipient.waits) ||
            heldDispatchWait(recipient.waits))
        ) {
          return strings.waiting.undatedLimit.sender(
            strings.accounts.clients[recipient.agent.client],
            recipient.agent.limit?.resets_at,
          );
        }
      }
    }
    return deliveryLabel(props.message);
  };
  const asks = () => {
    const { id } = props.message;
    if (!id) return undefined;
    return waitsForOwner(props.session, props.message) ||
      waiting?.answers.has(id)
      ? id
      : undefined;
  };
  return (
    <li
      class="message"
      data-owner={props.message.from === "owner" ? "" : undefined}
      data-kind={props.message.kind}
      data-message={props.message.id}
      data-found={props.found ? "" : undefined}
      tabindex={props.found ? -1 : undefined}
    >
      <p class="message-head">
        <span class="message-from">
          {props.session.partyName(props.message.from)}
        </span>
        <span class="muted">
          {" → "}
          {props.session.partyName(props.message.to)}
        </span>
        <time class="message-time">{props.message.at}</time>
      </p>
      <Show
        when={
          props.message.kind && props.message.kind !== "note"
            ? props.message.kind
            : null
        }
      >
        {(kind) => (
          <span class="message-kind">
            <Badge tone={kind() === "question" ? "warn" : "muted"}>
              {detail.messageKind[kind()]}
            </Badge>
          </span>
        )}
      </Show>
      <p class="message-text">
        <RichText text={props.message.text} />
      </p>
      <Show when={label()}>
        {(shown) => (
          <p class="message-delivery">
            <span
              class="agent-state"
              data-tone={
                props.message.delivery
                  ? deliveryTone[props.message.delivery.state]
                  : "muted"
              }
            >
              <span class="state-dot" aria-hidden="true" />
              <span>{shown()}</span>
            </span>
          </p>
        )}
      </Show>
      <Show when={asks()}>
        {(id) => (
          <>
            <Show when={waiting?.closedQuestion(id())}>
              <p class="muted">{detail.answer.closed}</p>
            </Show>
            <AnswerForm
              session={props.session}
              questionId={id()}
              asker={props.session.partyName(props.message.from)}
            />
          </>
        )}
      </Show>
    </li>
  );
}

/** A note from the owner to the task's holder (tasks.md 3.1). */
function WriteForm(props: { session: TeamSession; task: Task }) {
  const notice = useNotice();
  const fieldId = createUniqueId();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  let field: HTMLTextAreaElement | undefined;
  const holder = () => props.session.partyName(props.task.holder);
  // A team from the core re-reads its tasks after a reconnect: until it has,
  // the holder shown may be an older one, so the note waits in its field.
  const waiting = () => props.session.team.ready === false;
  const send = async () => {
    const typed = field?.value ?? "";
    const body = typed.trim();
    if (!body || busy() || waiting()) return;
    setBusy(true);
    setError(null);
    try {
      await props.session.write(props.task.id, body);
      // What the person has typed since then stays.
      if (field?.value === typed) field.value = "";
      notice.say(detail.write.sent(holder()));
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      class="composer"
      onSubmit={(event) => {
        event.preventDefault();
        void send();
      }}
    >
      <label for={fieldId} class="composer-label">
        {detail.write.label(holder())}
      </label>
      <div class="composer-row">
        <textarea
          id={fieldId}
          rows="2"
          ref={(element) => (field = element)}
          onKeyDown={(event) => {
            if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
              event.preventDefault();
              void send();
            }
          }}
        />
        <button type="submit" disabled={busy() || waiting()}>
          {detail.write.send}
        </button>
      </div>
      <Show when={waiting()}>
        <p class="muted" role="status">
          {detail.write.waiting}
        </p>
      </Show>
      <Show when={error()}>
        {(failure) => (
          <Show
            when={failure().cause instanceof CoreNotReady}
            fallback={
              <ErrorMessage error={failure().cause} place={answer.place} />
            }
          >
            {/* Nothing went out: the note waits in the field (tasks.md 3.1). */}
            <p class="core-error press-answer" role="alert" ref={answer.place}>
              {detail.write.offline}
            </p>
          </Show>
        )}
      </Show>
    </form>
  );
}

export function MessagesBody(props: {
  session: TeamSession;
  task: Task;
  /** A message a search opened. */
  found?: MessageAsk;
}) {
  // Each opening is shown once, when its message is in the thread: an older
  // one comes with a later read of the task's record.
  let thread: HTMLOListElement | undefined;
  let shown: MessageAsk | undefined;
  createEffect(
    () => {
      const ask = props.found;
      return ask && props.task.messages.some((each) => each.id === ask.id)
        ? ask
        : undefined;
    },
    (ask) => {
      if (!ask || ask === shown) return;
      shown = ask;
      // After the part has opened and the thread is drawn.
      requestAnimationFrame(() => {
        if (props.found !== ask || (ask.arrival && !ask.arrival.active()))
          return;
        const element = thread?.querySelector<HTMLElement>(
          `[data-message="${CSS.escape(ask.id)}"]`,
        );
        if (element && isRendered(element)) {
          revealQuietly(element, { block: "center" }, ask.arrival?.quiet);
          element.focus({ preventScroll: true });
        }
        ask.arrival?.finish();
      });
    },
  );
  const open = () =>
    props.task.status !== "merged" &&
    props.task.status !== "closed" &&
    props.task.holder !== null;
  return (
    <>
      <Show
        when={props.task.messages.length > 0}
        fallback={<p class="muted">{detail.messagesEmpty}</p>}
      >
        <ol
          class="thread"
          aria-label={detail.messages}
          ref={(element) => (thread = element)}
        >
          {/* By id: a field in it keeps its text and the focus while the
              task is read again. */}
          <For
            each={props.task.messages}
            keyed={(message) => message.id ?? message}
          >
            {(message) => (
              <ThreadItem
                session={props.session}
                message={message()}
                found={props.found?.id === message().id}
              />
            )}
          </For>
        </ol>
      </Show>
      {/* The owner may write the first note too (tasks.md 9.2). */}
      <Show when={open()}>
        <WriteForm session={props.session} task={props.task} />
      </Show>
    </>
  );
}

/** An open question that the owner is to answer: sent to them, or gone up. */
function waitsForOwner(session: TeamSession, message: TaskMessage): boolean {
  if (message.kind !== "question" || message.answered) return false;
  if (message.to === "owner") return true;
  // One that went up is the owner's only while the core lists it as open:
  // the end of the work closes it too (tasks.md 3.6).
  return (
    message.raisedToOwner === true &&
    session.team.questions?.some(({ id }) => id === message.id) === true
  );
}

/** An open question to the owner in the thread. */
export function asksOwner(session: TeamSession, task: Task): boolean {
  return task.messages.some((message) => waitsForOwner(session, message));
}

// ------------------------------------------------------------ review

function coverageMark(
  coverage: Coverage,
): { tone: Tone; label: string } | null {
  switch (coverage.kind) {
    case "same":
      return null;
    case "carried":
      return { tone: "accent", label: detail.carried(coverage.commit) };
    case "stale":
      return {
        tone: "warn",
        label:
          coverage.commit === null
            ? detail.staleReport
            : detail.stale(coverage.commit),
      };
  }
}

/** The report of a round or a check, read on tap. */
function ReportButton(props: {
  session: TeamSession;
  reportId: string | null;
  label: string;
}) {
  const regionId = createUniqueId();
  const [shown, setShown] = createSignal(false);
  const [body, setBody] = createSignal<string | null | undefined>(undefined);
  const phone = createPhone();
  const [failed, setFailed] = createSignal(false);
  const toggle = () => {
    const next = !shown();
    setShown(next);
    const id = props.reportId;
    if (!next || !id || body() !== undefined) return;
    setFailed(false);
    props.session.report(id).then(setBody, () => setFailed(true));
  };
  return (
    <Show when={props.reportId}>
      <button
        type="button"
        class="quiet review-report-toggle"
        aria-expanded={shown() ? "true" : "false"}
        aria-controls={regionId}
        aria-label={props.label}
        onClick={toggle}
      >
        {detail.report}
      </button>
      <div id={regionId} class="review-report" hidden={!shown()}>
        <Show when={shown()}>
          <Show
            when={!failed()}
            fallback={<p class="muted">{detail.reportFailed}</p>}
          >
            <Show
              when={body() !== undefined}
              fallback={<p class="muted">{text.loading}</p>}
            >
              <Show
                when={body()}
                fallback={<p class="muted">{detail.reportGone}</p>}
              >
                {(report) => (
                  <div class="review-report-text">
                    <Markdown body={report()} phone={phone()} heading={5} />
                  </div>
                )}
              </Show>
            </Show>
          </Show>
        </Show>
      </div>
    </Show>
  );
}

function RoundItem(props: { session: TeamSession; entry: ReviewRound }) {
  const mark = () => coverageMark(props.entry.coverage);
  const makers = () =>
    props.entry.makers.map((maker) => detail.maker[maker]).join(", ");
  return (
    <li
      class="review-entry"
      data-kind="review"
      data-verdict={props.entry.verdict}
    >
      <p class="review-entry-head">
        <span class="review-entry-name">
          {props.entry.part
            ? detail.reviewPart(
                props.entry.budgetRound ?? props.entry.round,
                props.entry.part.position,
                props.entry.part.total,
                props.entry.part.scope,
              )
            : detail.roundOf(props.entry.round)}
        </span>
        <PartyLink
          session={props.session}
          id={props.entry.reviewer}
          place={`review-${props.entry.id}`}
        />
        <Show when={makers()}>
          {(names) => <span class="muted">{detail.makers(names())}</span>}
        </Show>
        <time class="message-time">{props.entry.at}</time>
      </p>
      <span class="team-badges">
        <Badge tone={props.entry.verdict === "approve" ? "ok" : "danger"}>
          {detail.verdictOf[props.entry.verdict]}
        </Badge>
        <Show when={mark()}>
          {(shown) => <Badge tone={shown().tone}>{shown().label}</Badge>}
        </Show>
      </span>
      <Show when={props.entry.sameMaker !== null}>
        <p class="review-exception">
          {detail.sameMaker(props.entry.sameMaker ?? "")}
        </p>
      </Show>
      <Show when={props.entry.findingIds.length > 0}>
        <p class="muted review-entry-findings" translate="no">
          {detail.reported(props.entry.findingIds.join(", "))}
        </p>
      </Show>
      <Show when={props.entry.unnamed}>
        {(unnamed) => (
          <p class="muted review-entry-files">
            {unnamed().length === 0
              ? detail.filesNamed
              : detail.filesUnnamed(unnamed().join(", "))}
          </p>
        )}
      </Show>
      <ReportButton
        session={props.session}
        reportId={props.entry.reportId}
        label={detail.reportOf(detail.roundOf(props.entry.round))}
      />
    </li>
  );
}

function FixItem(props: { session: TeamSession; entry: FixCheck }) {
  const mark = () => coverageMark(props.entry.coverage);
  return (
    <li class="review-entry" data-kind="verification">
      <p class="review-entry-head">
        <span class="review-entry-name">{detail.fixCheck}</span>
        <span>{props.session.partyName(props.entry.by)}</span>
        <span class="muted">{detail.fixCause[props.entry.cause]}</span>
        <time class="message-time">{props.entry.at}</time>
      </p>
      <Show when={mark()}>
        {(shown) => (
          <span class="team-badges">
            <Badge tone={shown().tone}>{shown().label}</Badge>
          </span>
        )}
      </Show>
      <Show when={props.entry.outside.length > 0}>
        <p class="muted" translate="no">
          {detail.outside(props.entry.outside.join(", "))}
        </p>
      </Show>
      <Show when={props.entry.whyBounded}>
        {(why) => <p class="muted">{detail.whyBounded(why())}</p>}
      </Show>
      <ReportButton
        session={props.session}
        reportId={props.entry.reportId}
        label={detail.reportOf(detail.fixCheck)}
      />
    </li>
  );
}

function FindingItem(props: { finding: FindingRecord }) {
  const last = () => props.finding.severities.at(-1) ?? "minor";
  const action = () => props.finding.action;
  return (
    <li class="finding" data-severity={last()}>
      <span class="finding-head">
        <span class="finding-id" translate="no">
          {props.finding.id}
        </span>
        <span class="finding-severities" aria-label={detail.severities}>
          <For each={props.finding.severities}>
            {(severity) => (
              <Badge tone={severity === "blocking" ? "danger" : "muted"}>
                {detail.severity[severity]}
              </Badge>
            )}
          </For>
        </span>
      </span>
      <span class="finding-text">
        <RichText text={props.finding.text} />
      </span>
      <Show when={props.finding.where}>
        {(where) => (
          <code class="finding-where" translate="no">
            {where()}
          </code>
        )}
      </Show>
      <span class="finding-action" data-open={action() ? undefined : ""}>
        {action()
          ? detail.findingAction[action()?.action ?? "fixed"](
              action()?.ref ?? "",
            )
          : detail.findingOpen}
      </span>
    </li>
  );
}

export function lastVerdict(log: ReviewLog | undefined) {
  const rounds = (log?.entries ?? []).filter(
    (entry): entry is ReviewRound => entry.kind === "review",
  );
  return rounds.at(-1)?.verdict ?? null;
}

/** Blocking findings that have no action yet. */
export function openBlocking(log: ReviewLog | undefined): number {
  return (log?.findings ?? []).filter(
    (finding) => !finding.action && finding.severities.at(-1) === "blocking",
  ).length;
}

function ReviewHoldBody(props: {
  session: TeamSession;
  hold: Common_TaskReviewHold;
  taskId: string;
  showCount?: boolean;
  actionable: boolean;
}) {
  const words = detail.reviewHold;
  const [selected, select] = createSignal<Common_TaskReviewHold>();
  const target = () =>
    props.hold.reviewer?.assignment_id ?? props.hold.split_assignment_id;
  const reason = () => {
    const reviewer = props.hold.reviewer;
    if (!reviewer) return words.unassigned;
    const name = props.session.partyName(partyOf(reviewer.holder));
    return props.hold.parts_left ? words.part(name) : words.whole(name);
  };
  return (
    <div class="review-hold">
      <Show when={props.showCount && props.hold.parts_left}>
        {(count) => <p>{words.count(count())}</p>}
      </Show>
      <p>{reason()}</p>
      <Show when={props.actionable && target()}>
        <button type="button" onClick={() => select(props.hold)}>
          {props.hold.reviewer ? words.recall : words.callOff}
        </button>
      </Show>
      <Show when={selected()} keyed>
        {(hold) => (
          <ReviewHoldDialog
            session={props.session}
            taskId={props.taskId}
            hold={hold}
            onClose={() => select(undefined)}
          />
        )}
      </Show>
    </div>
  );
}

function ReviewHoldDialog(props: {
  session: TeamSession;
  taskId: string;
  hold: Common_TaskReviewHold;
  onClose: () => void;
}) {
  const words = detail.reviewHold;
  const titleId = createUniqueId();
  const reasonId = createUniqueId();
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  const notice = useNotice();
  const splitRound = !props.hold.reviewer;
  const title = splitRound ? words.callOff : words.recall;
  const assignmentId =
    props.hold.reviewer?.assignment_id ?? props.hold.split_assignment_id;
  let dialog: HTMLDialogElement | undefined;
  let cancel: HTMLButtonElement | undefined;
  onSettled(() => {
    dialog?.showModal();
    cancel?.focus({ preventScroll: true });
  });
  async function submit(data: FormData) {
    const why = String(data.get("reason") ?? "").trim();
    if (!assignmentId || !why || busy()) return;
    setBusy(true);
    setError(null);
    try {
      await props.session.recallTask(props.taskId, why, {
        assignmentId,
        splitRound,
      });
      notice.say(
        splitRound ? words.calledOff : detail.actions.recalled(props.taskId),
      );
      dialog?.close();
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  }
  return (
    <dialog
      class="core-dialog"
      aria-labelledby={titleId}
      ref={(element) => (dialog = element)}
      onClose={props.onClose}
      onCancel={(event) => {
        if (busy()) event.preventDefault();
      }}
    >
      <h2 id={titleId}>{title}</h2>
      <p>
        {splitRound
          ? props.hold.previous_approval
            ? words.consequence
            : words.needsReview
          : detail.actions.hint.recall}
      </p>
      <form
        class="core-form task-action-form"
        onSubmit={(event) => {
          event.preventDefault();
          void submit(new FormData(event.currentTarget));
        }}
      >
        <div class="single-agent-field">
          <label for={reasonId}>{detail.actions.reason}</label>
          <textarea id={reasonId} name="reason" rows="2" required />
        </div>
        <div class="approval-actions">
          <button
            ref={(element) => (cancel = element)}
            type="button"
            class="quiet"
            disabled={busy()}
            onClick={() => dialog?.close()}
          >
            {splitRound ? words.keepReview : detail.actions.cancel}
          </button>
          <button type="submit" class="primary" disabled={busy()}>
            {title}
          </button>
        </div>
        <Show when={error()}>
          {(failure) => (
            <ErrorMessage error={failure().cause} place={answer.place} />
          )}
        </Show>
      </form>
    </dialog>
  );
}

export function ReviewRoundPermission(props: {
  session: TeamSession;
  task: Task;
}) {
  const [busy, setBusy] = createSignal(false);
  const [failure, setFailure] = createSignal<{ cause: unknown }>();
  const board = () => props.session.board;
  const exhausted = () => {
    const rounds = props.task.rounds;
    return props.task.status !== "closed" &&
      props.task.status !== "merged" &&
      !props.task.board?.archived_at &&
      rounds?.opening &&
      rounds.needsNewRound &&
      rounds.used >= rounds.max
      ? rounds
      : null;
  };
  const allow = async () => {
    const rounds = exhausted();
    const actions = board();
    if (
      busy() ||
      !rounds?.opening ||
      !actions?.mayAllowReviewRound?.(props.task.id)
    )
      return;
    setFailure(undefined);
    setBusy(true);
    try {
      await actions.update(props.task.id, {
        allow_review_round: {
          opening: rounds.opening,
          rounds_used: rounds.used,
          max_rounds: rounds.max,
        },
      });
    } catch (cause) {
      setFailure({ cause });
    } finally {
      setBusy(false);
    }
  };
  return (
    <Show when={exhausted()}>
      {(rounds) => (
        <div class="team-card-meta">
          <Show
            when={rounds().roundGranted}
            fallback={
              <>
                <p>{detail.roundLimit(rounds().used, rounds().max)}</p>
                <Show when={board()?.mayAllowReviewRound?.(props.task.id)}>
                  <button
                    type="button"
                    disabled={busy()}
                    onClick={() => void allow()}
                  >
                    {detail.allowRound}
                  </button>
                </Show>
              </>
            }
          >
            <p role="status">{detail.roundAllowed}</p>
          </Show>
          <Show when={failure()}>
            {(error) => <ErrorMessage error={error().cause} />}
          </Show>
        </div>
      )}
    </Show>
  );
}

export function ReviewLogBody(props: {
  session: TeamSession;
  task: Task;
  log: ReviewLog;
  actionable: boolean;
}) {
  const rounds = () =>
    props.log.entries.filter((entry) => entry.kind === "review").length;
  return (
    <>
      <p class="team-card-meta muted">
        {props.task.rounds?.partPlan
          ? detail.partPlan(props.task.rounds.partPlan, props.task.rounds.max)
          : detail.roundsUsed(
              props.task.rounds?.used ?? rounds(),
              props.task.rounds?.max ?? props.log.maxRounds,
            )}
      </p>
      <Show when={props.task.rounds?.hold}>
        {(hold) => (
          <ReviewHoldBody
            session={props.session}
            hold={hold()}
            taskId={props.task.id}
            actionable={props.actionable}
          />
        )}
      </Show>
      <Show
        when={props.log.entries.length > 0}
        fallback={<p class="muted">{detail.reviewNone}</p>}
      >
        <ol class="review-entries" aria-label={detail.rounds}>
          <For each={props.log.entries}>
            {(entry) => {
              switch (entry.kind) {
                case "review":
                  return <RoundItem session={props.session} entry={entry} />;
                case "verification":
                  return <FixItem session={props.session} entry={entry} />;
                case "no_answer":
                  return (
                    <li class="review-entry" data-kind="no_answer">
                      <p class="review-entry-head">
                        <span class="review-entry-name">
                          {entry.scope || detail.reviewAttempt}
                        </span>
                        <PartyLink
                          session={props.session}
                          id={entry.reviewer}
                          place={`review-${entry.id}`}
                        />
                        <time class="message-time">{entry.at}</time>
                      </p>
                      <span class="team-badges">
                        <Badge tone="muted">{detail.reviewNoAnswer}</Badge>
                      </span>
                    </li>
                  );
              }
            }}
          </For>
        </ol>
      </Show>
      <Show when={props.log.findings.length > 0}>
        <h5 class="team-subhead">{detail.findings}</h5>
        <ul class="findings" aria-label={detail.findings}>
          <For each={props.log.findings}>
            {(finding) => <FindingItem finding={finding} />}
          </For>
        </ul>
      </Show>
    </>
  );
}

// ------------------------------------------------------------ checks

const attemptTone: Record<TaskCheckStatus, Tone> = {
  queued: "muted",
  running: "accent",
  passed: "ok",
  failed: "danger",
  missing: "warn",
  unavailable: "muted",
};

function AttemptItem(props: { attempt: CheckAttempt }) {
  const why = () =>
    props.attempt.superseded
      ? detail.superseded
      : props.attempt.pullRequest
        ? detail.pullRequest
        : props.attempt.refused && props.attempt.refused !== "conclusion"
          ? detail.refused[props.attempt.refused]
          : null;
  return (
    <li
      class="check-attempt"
      data-superseded={props.attempt.superseded ? "" : undefined}
    >
      <Show
        when={props.attempt.url}
        fallback={
          <span translate="no">
            {detail.attempt(props.attempt.run, props.attempt.attempt)}
          </span>
        }
      >
        {(url) => (
          <a
            href={url()}
            target="_blank"
            rel="noopener noreferrer"
            translate="no"
          >
            {detail.attempt(props.attempt.run, props.attempt.attempt)}
          </a>
        )}
      </Show>
      <Badge tone={attemptTone[props.attempt.status]}>
        {detail.checkItem[props.attempt.status]}
      </Badge>
      <Show when={why()}>
        {(reason) => (
          <span class="check-why">{detail.doesNotCount(reason())}</span>
        )}
      </Show>
    </li>
  );
}

export function AttemptList(props: { attempts: CheckAttempt[] }) {
  return (
    <ul class="check-attempts" aria-label={detail.attempts}>
      <For each={props.attempts}>
        {(attempt) => <AttemptItem attempt={attempt} />}
      </For>
    </ul>
  );
}

// ------------------------------------------------------------ merge

const itemTone: Record<MergeItem["state"], Tone> = {
  pass: "ok",
  fail: "danger",
  pending: "warn",
  not_required: "muted",
};

function MergeItemRow(props: {
  item: MergeItem;
  target: string | null;
  session?: TeamSession;
  taskId?: string;
  actionable?: boolean;
}) {
  // The target branch by its name once the core resolved it (tasks.md 5.6).
  const name = () =>
    props.item.name === "base_contained" && props.target
      ? detail.targetItem(props.target)
      : detail.mergeItem[props.item.name];
  const noChecks = () => withoutChecks(props.item);
  const visibleHold = () => {
    const { reviewHold } = props.item;
    const { session, taskId } = props;
    return reviewHold && session && taskId
      ? { reviewHold, session, taskId }
      : null;
  };
  const reason = () => {
    const code = props.item.reason;
    if (!code) return null;
    if ((code === "behind" || code === "target_unknown") && props.target)
      return detail.targetReason[code](props.target);
    return detail.mergeReason[code as keyof typeof detail.mergeReason] ?? code;
  };
  return (
    <li
      class="merge-item"
      data-state={props.item.state}
      data-item={props.item.name}
    >
      <Show
        when={!noChecks()}
        fallback={<span class="merge-item-name">{detail.noChecks}</span>}
      >
        <span class="merge-item-name">{name()}</span>
        <Badge tone={itemTone[props.item.state]}>
          {detail.itemState[props.item.state]}
        </Badge>
        <Show
          when={visibleHold()}
          fallback={
            <Show when={props.item.state !== "pass" && reason()}>
              {(why) => <span class="merge-item-reason">{why()}</span>}
            </Show>
          }
        >
          {(value) => (
            <ReviewHoldBody
              session={value().session}
              hold={value().reviewHold}
              taskId={value().taskId}
              showCount
              actionable={props.actionable === true}
            />
          )}
        </Show>
      </Show>
    </li>
  );
}

export function MergeItems(props: {
  items: MergeItem[];
  label: string;
  target?: string | null;
  session?: TeamSession;
  taskId?: string;
  actionable?: boolean;
}) {
  return (
    <ul class="merge-items" aria-label={props.label}>
      <For each={props.items}>
        {(item) => (
          <MergeItemRow
            item={item}
            target={props.target ?? null}
            session={props.session}
            taskId={props.taskId}
            actionable={props.actionable}
          />
        )}
      </For>
    </ul>
  );
}

/** Items of a single task, failing first; nine together. */
export function mergeList(merge: Merge): MergeItem[] {
  const all = [...(merge.items ?? []), ...(merge.members?.[0]?.items ?? [])];
  const order = { fail: 0, pending: 1, pass: 2, not_required: 3 } as const;
  return all.sort((a, b) => order[a.state] - order[b.state]);
}

/** Items that do not pass, for the folded line and the badge. */
export function failingItems(merge: Merge): number {
  const members = merge.members ?? [];
  return [
    ...(merge.items ?? []),
    ...members.flatMap((member) => member.items),
  ].filter((item) => item.state === "fail" || item.state === "pending").length;
}

export function MergeBody(props: {
  session: TeamSession;
  merge: Merge;
  taskId: string;
  actionable: boolean;
}) {
  const stack = () => (props.merge.members?.length ?? 0) > 1;
  const unapproved = () =>
    props.merge.status === "merged" &&
    props.merge.items !== undefined &&
    props.merge.approval === null;
  return (
    <>
      <Show when={unapproved()}>
        <p class="merge-unapproved">
          <Badge tone="warn">{detail.unapproved}</Badge>
        </p>
      </Show>
      <Show
        when={props.merge.items}
        fallback={
          <p>{props.merge.note ?? detail.mergeNote[props.merge.status]}</p>
        }
      >
        <Show
          when={stack()}
          fallback={
            <MergeItems
              items={mergeList(props.merge)}
              label={detail.mergeItems}
              target={props.merge.target}
              session={props.session}
              taskId={props.taskId}
              actionable={props.actionable}
            />
          }
        >
          <MergeItems
            items={props.merge.items ?? []}
            label={detail.mergeWhole}
            target={props.merge.target}
          />
          <h5 class="team-subhead">
            {detail.stack(
              (props.merge.members ?? [])
                .map((member) => member.task)
                .join(" → "),
            )}
          </h5>
          <ol class="merge-members">
            <For each={props.merge.members ?? []}>
              {(member) => (
                <li class="merge-member">
                  <p class="merge-member-name" translate="no">
                    {member.task}
                  </p>
                  <MergeItems
                    items={member.items}
                    label={detail.memberItems(member.task)}
                    session={props.session}
                    taskId={member.task}
                    actionable={props.actionable}
                  />
                </li>
              )}
            </For>
          </ol>
        </Show>
      </Show>
      <Show when={props.merge.items !== undefined}>
        <p class="team-card-meta muted">
          {props.merge.approval
            ? detail.approvedBy(
                props.session.partyName(props.merge.approval.by),
                props.merge.approval.at,
              )
            : props.merge.status === "merged"
              ? detail.noApproval
              : detail.notApproved}
        </p>
      </Show>
      <Show when={props.merge.status === "merged" && props.merge.method}>
        {(method) => (
          <p class="team-card-meta muted">
            {detail.method(detail.methods[method()])}
          </p>
        )}
      </Show>
      <Show
        when={
          props.merge.commits && props.merge.commits.length > 0
            ? props.merge.commits
            : null
        }
        fallback={
          <Show when={props.merge.commit}>
            {(commit) => (
              <p class="team-card-meta muted" translate="no">
                {detail.mergeCommit(commit())}
              </p>
            )}
          </Show>
        }
      >
        {(commits) => (
          <p class="team-card-meta muted merge-commits" translate="no">
            {detail.mergeCommits(commits().join(", "))}
          </p>
        )}
      </Show>
    </>
  );
}

// ------------------------------------------------------------ close

const closeFields: readonly CloseField[] = [
  "gate",
  "first_gate",
  "reviews",
  "verdict",
  "accepted",
  "serious",
  "findings",
  "rollback",
  "commits",
  "size",
];

/** A close field as text; null when it was never recorded. */
function closeValue(close: CloseRecord, field: CloseField): string | null {
  const words = detail.closeValue;
  switch (field) {
    case "gate":
      if (close.gate === null) return null;
      return close.gate === "none" && close.noChecks
        ? detail.noChecks
        : words.gate[close.gate];
    case "first_gate":
      return close.firstGate === null ? null : words.gate[close.firstGate];
    case "reviews":
      return close.reviews === null ? null : strings.number(close.reviews);
    case "verdict":
      return close.verdict === null ? null : detail.verdictOf[close.verdict];
    case "accepted":
      return close.accepted === null ? null : words.accepted[close.accepted];
    case "serious":
      return close.serious === null ? null : strings.number(close.serious);
    case "findings":
      return close.findings === null ? null : words.findings(close.findings);
    case "rollback":
      return close.rollback === null ? null : strings.number(close.rollback);
    case "commits":
      return close.commits === null
        ? null
        : close.commits.length === 0
          ? words.noCommits
          : close.commits.join(", ");
    case "size":
      return close.size === null
        ? null
        : words.size(close.size.files, close.size.added, close.size.deleted);
  }
}

export function outcomeLabel(
  outcome: TaskOutcome,
  supersededBy: string | null,
): string {
  return outcome === "superseded" && supersededBy
    ? detail.supersededBy(supersededBy)
    : detail.outcome[outcome];
}

export function CloseBody(props: { session: TeamSession; close: CloseRecord }) {
  return (
    <>
      <p class="team-card-meta">
        <span>
          {detail.closedBy(
            props.session.partyName(props.close.by),
            props.close.at,
          )}
        </span>
      </p>
      <Show when={props.close.note}>
        {(note) => (
          <p class="close-note">
            <RichText text={note()} />
          </p>
        )}
      </Show>
      <dl class="close-facts">
        <For each={closeFields}>
          {(field) => {
            const value = () => closeValue(props.close, field);
            const missing = () =>
              value() === null || props.close.missing.includes(field);
            return (
              <div data-field={field}>
                <dt>{detail.closeField[field]}</dt>
                <dd data-missing={missing() ? "" : undefined}>
                  <span translate={field === "commits" ? "no" : undefined}>
                    {missing() ? detail.notRecorded : value()}
                  </span>
                  <Show when={props.close.typed.includes(field)}>
                    <Badge tone="muted">{detail.typed}</Badge>
                  </Show>
                </dd>
              </div>
            );
          }}
        </For>
      </dl>
    </>
  );
}

// ------------------------------------------------------------ owner actions

type ActionKind = "recall" | "close" | "reopen";

const outcomes: readonly TaskOutcome[] = [
  "abandoned",
  "superseded",
  "unknown",
  "merged",
];

/** The form of one action; its first field takes focus when it opens. */
function ActionForm(props: {
  session: TeamSession;
  task: Task;
  kind: ActionKind;
  id: string;
  onLeave: () => void;
  onDone: () => void;
}) {
  const notice = useNotice();
  const [outcome, setOutcome] = createSignal<TaskOutcome>("abandoned");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  const reasonId = createUniqueId();
  const keyId = createUniqueId();
  let form: HTMLFormElement | undefined;
  onSettled(() => form?.querySelector<HTMLElement>("textarea, input")?.focus());
  // A task merges by its commit through the lead; only a report closes as merged.
  const choices = createMemo(() =>
    outcomes.filter(
      (item) => item !== "merged" || props.task.offers === "report",
    ),
  );
  const title = () => detail.actions.title[props.kind](props.task.id);
  const run = async (data: FormData) => {
    const reason = String(data.get("reason") ?? "").trim();
    if (props.kind !== "close" && !reason) return;
    setBusy(true);
    setError(null);
    try {
      if (props.kind === "recall") {
        await props.session.recallTask(props.task.id, reason);
        notice.say(detail.actions.recalled(props.task.id));
      } else if (props.kind === "reopen") {
        await props.session.reopenTask(
          props.task.id,
          reason,
          data.get("regression") === "on",
        );
        notice.say(detail.actions.reopened(props.task.id));
      } else {
        const key = String(data.get("key") ?? "").trim();
        await props.session.closeTask(
          props.task.id,
          outcome(),
          reason,
          outcome() === "superseded" && key ? key : null,
        );
        notice.say(detail.actions.closed(props.task.id));
      }
      props.onDone();
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      id={props.id}
      class="core-form task-action-form"
      aria-label={title()}
      ref={(element) => (form = element)}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || event.defaultPrevented) return;
        event.preventDefault();
        props.onLeave();
      }}
      onSubmit={(event) => {
        event.preventDefault();
        void run(new FormData(event.currentTarget));
      }}
    >
      <div class="role-set-head">
        <h5>{title()}</h5>
        <button
          type="button"
          class="icon-button quiet"
          aria-label={detail.actions.cancel}
          onClick={() => props.onLeave()}
        >
          <span aria-hidden="true">×</span>
        </button>
      </div>
      <p class="muted">{detail.actions.hint[props.kind]}</p>
      <Show when={props.kind === "close"}>
        <fieldset class="choices">
          <legend>{detail.actions.outcome}</legend>
          <For each={choices()}>
            {(item) => (
              <label class="choice">
                <input
                  type="radio"
                  name="outcome"
                  value={item}
                  checked={outcome() === item}
                  onChange={() => setOutcome(item)}
                />
                <span class="choice-text">
                  <span class="choice-label">{detail.outcome[item]}</span>
                </span>
              </label>
            )}
          </For>
        </fieldset>
        <Show when={outcome() === "superseded"}>
          <div class="single-agent-field">
            <label for={keyId}>{detail.actions.replacedBy}</label>
            <input id={keyId} name="key" autocomplete="off" translate="no" />
          </div>
        </Show>
      </Show>
      <div class="single-agent-field">
        <label for={reasonId}>
          {props.kind === "close" ? detail.actions.note : detail.actions.reason}
        </label>
        <textarea
          id={reasonId}
          name="reason"
          rows="2"
          required={props.kind !== "close"}
        />
      </div>
      <Show when={props.kind === "reopen"}>
        <label class="choice">
          <input type="checkbox" name="regression" />
          <span class="choice-text">
            <span class="choice-label">{detail.actions.regression}</span>
          </span>
        </label>
      </Show>
      <div class="approval-actions">
        <button
          type="submit"
          class="primary"
          data-danger={props.kind === "close" ? "" : undefined}
          disabled={busy()}
        >
          {detail.actions.confirm[props.kind]}
        </button>
        <button type="button" class="quiet" onClick={() => props.onLeave()}>
          {detail.actions.cancel}
        </button>
      </div>
      <Show when={error()}>
        {(failure) => (
          <ErrorMessage error={failure().cause} place={answer.place} />
        )}
      </Show>
    </form>
  );
}

/** «Отозвать», «Закрыть задачу», «Открыть снова» with their reasons. */
export function TaskActions(props: { session: TeamSession; task: Task }) {
  const [action, setAction] = createSignal<ActionKind | null>(null);
  const formId = createUniqueId();
  let opener: HTMLElement | null = null;
  const closed = () =>
    props.task.status === "merged" || props.task.status === "closed";
  const begin = (kind: ActionKind, event: MouseEvent) => {
    opener = event.currentTarget as HTMLElement;
    setAction(kind);
  };
  const leave = () => {
    setAction(null);
    if (opener?.isConnected) opener.focus();
    opener = null;
  };
  const button = (kind: ActionKind) => (
    <button
      type="button"
      aria-expanded={action() === kind ? "true" : "false"}
      aria-controls={formId}
      onClick={(event) => begin(kind, event)}
    >
      {detail.actions[kind]}
    </button>
  );
  return (
    <div class="task-actions">
      <div
        class="task-actions-row"
        role="group"
        aria-label={detail.actions.label}
      >
        <Show when={!closed()} fallback={button("reopen")}>
          <Show when={props.task.holder && props.task.holder !== "owner"}>
            {button("recall")}
          </Show>
          {button("close")}
        </Show>
      </div>
      <Show when={action()} keyed>
        {(kind) => (
          <ActionForm
            session={props.session}
            task={props.task}
            kind={kind}
            id={formId}
            onLeave={leave}
            onDone={() => {
              setAction(null);
              opener = null;
            }}
          />
        )}
      </Show>
    </div>
  );
}
