// A task's detail: where it is on its path and who handed it to whom, the
// request, the messages, the review, the checks and the merge, and the close
// record once closed. On a phone every part folds to one line and the first
// part that needs attention is open (tasks.md 9.2).
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  untrack,
  useContext,
} from "solid-js";
import { usePlanRead } from "../accounts/AccountPlanStatus";
import { reasonText } from "../core/errors";
import { ProjectsSourceContext } from "../data/projects-source";
import { CoreSilent } from "../ipc/client";
import { strings } from "../strings";
import { BoardTaskDetails } from "./BoardTaskDetails";
import { TaskDispatch, TaskMergeApproval } from "./TaskActions";
import type { TaskInspectionSlot } from "./task-actions";
import { PartyLink, TaskFolder } from "./PartyLink";
import {
  Badge,
  PathSteps,
  RichText,
  TeamBack,
  type Tone,
  checkTone,
  holderProblem,
  mergeTone,
  taskTone,
  verdictTone,
} from "./parts";
import type { TeamSession } from "./session";
import { TaskStrictnessPart } from "./TaskStrictness";
import {
  createStopClock,
  silent,
  stopTone,
  stopWords,
  stoppedOf,
  type Stopped,
} from "./stop";
import {
  AttemptList,
  CloseBody,
  MergeBody,
  MessagesBody,
  RequestBody,
  ReviewLogBody,
  ReviewRoundPermission,
  TaskActions,
  TaskPart,
  asksOwner,
  createPhone,
  failingItems,
  lastVerdict,
  openBlocking,
  outcomeLabel,
  type MessageAsk,
} from "./TaskParts";
import { taskActionCopy } from "./task-actions-copy";
import { waitingForPlan, waitingLetter } from "./waiting-letter";
import {
  isClosed,
  type CheckItem,
  type Checks,
  type Handoff,
  type Party,
  type Review,
  type ReviewLog,
  type Task,
} from "./team-source";

const text = strings.team;
const detail = text.task;

const handoffTone: Record<Handoff["kind"], Tone> = {
  assign: "muted",
  return: "warn",
  replace: "accent",
  merge: "ok",
  recall: "warn",
  close: "muted",
  reopen: "accent",
};

function HandoffItem(props: { session: TeamSession; handoff: Handoff }) {
  /**
   * "ПМ → Лид"; a new session keeps the role: "Воркер 1: новая сессия";
   * another agent that takes over says so: "Воркер 2 продолжил за Воркер 1".
   */
  const who = () => {
    const { from, to, kind } = props.handoff;
    const name = (party: Party | null) => props.session.partyName(party);
    if (kind === "replace" && to === from) return detail.newSession(name(from));
    if (kind === "replace" && to) return detail.tookOver(name(to), name(from));
    if (kind === "close") return name(from);
    const target = to ? name(to) : detail.mergedInto;
    return `${name(from)} → ${target}`;
  };
  return (
    <li class="handoff" data-kind={props.handoff.kind}>
      <span class="handoff-time" translate="no">
        {props.handoff.at}
      </span>
      <span class="handoff-body">
        <span class="handoff-who">{who()}</span>
        <Show when={props.handoff.kind !== "assign"}>
          <Badge tone={handoffTone[props.handoff.kind]}>
            {detail.handoff[props.handoff.kind]}
          </Badge>
        </Show>
        <Show when={props.handoff.cause}>
          {(cause) => (
            <span class="handoff-cause">{detail.cause[cause()]}</span>
          )}
        </Show>
        <Show when={props.handoff.note}>
          <span class="handoff-note">
            <RichText text={props.handoff.note} />
          </span>
        </Show>
      </span>
    </li>
  );
}

/** The legacy single review of a demo task as a log of one round. */
function legacyLog(task: Task): ReviewLog | null {
  const review = task.review;
  if (!review) return null;
  return {
    entries: [],
    findings: review.findings.map((finding) => ({
      id: finding.id,
      text: finding.text,
      where: finding.where,
      severities: [finding.severity],
      action: null,
    })),
    maxRounds: 0,
  };
}

function LegacyReview(props: {
  session: TeamSession;
  review: Review;
  onOpenAgent: (agentId: string, opener: string) => void;
}) {
  return (
    <>
      <p class="team-card-meta">
        <PartyLink
          session={props.session}
          id={props.review.reviewer}
          place="reviewer"
          onOpen={props.onOpenAgent}
        />
        <span class="muted">{text.tasks.round(props.review.round)}</span>
      </p>
      <Show
        when={props.review.findings.length > 0}
        fallback={<p class="muted">{detail.noFindings}</p>}
      >
        <ul class="findings" aria-label={detail.findings}>
          <For each={props.review.findings}>
            {(finding) => (
              <li class="finding" data-severity={finding.severity}>
                <span class="finding-head">
                  <span class="finding-id" translate="no">
                    {finding.id}
                  </span>
                  <Badge
                    tone={finding.severity === "blocking" ? "danger" : "muted"}
                  >
                    {detail.severity[finding.severity]}
                  </Badge>
                </span>
                <span class="finding-text">{finding.text}</span>
                <Show when={finding.where}>
                  {(where) => (
                    <code class="finding-where" translate="no">
                      {where()}
                    </code>
                  )}
                </Show>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </>
  );
}

function CheckList(props: { label: string; items: CheckItem[] }) {
  return (
    <ul class="checks" aria-label={props.label}>
      <For each={props.items}>
        {(item) => (
          <li class="check" data-status={item.status}>
            <span class="check-name" translate="no">
              {item.name}
            </span>
            <Badge tone={checkTone[item.status]}>
              {detail.checkItem[item.status]}
            </Badge>
            <span class="check-detail">
              {item.pullRequestOnly ? detail.pullRequestOnly : item.detail}
            </span>
            <Show when={item.attempts}>
              {(attempts) => <AttemptList attempts={attempts()} />}
            </Show>
          </li>
        )}
      </For>
    </ul>
  );
}

/** What stands still beside the CI state, or waits for a person. */
function StandingCheck(props: { standing: NonNullable<Task["ciStanding"]> }) {
  const said = () => {
    const { state, check, since, can_approve } = props.standing;
    const at = text.at(since);
    return state === "approval"
      ? detail.standing.approval(check, at, can_approve === true)
      : detail.standing[state](check, at);
  };
  return (
    <p class="task-ended" data-standing={props.standing.state}>
      <Badge tone="warn">{detail.standing.short[props.standing.state]}</Badge>
      <span>{said()}</span>
      <a href={props.standing.url} target="_blank" rel="noopener noreferrer">
        {detail.standing.open}
      </a>
    </p>
  );
}

function ChecksBody(props: { task: Task; checks: Checks | null }) {
  return (
    <>
      <Show when={props.task.ciStanding}>
        {(standing) => <StandingCheck standing={standing()} />}
      </Show>
      <CheckResults task={props.task} checks={props.checks} />
    </>
  );
}

function CheckResults(props: { task: Task; checks: Checks | null }) {
  /** Beside a check that stands still, "running" would deny the line above. */
  const denied = () => {
    const state = props.task.ciStanding?.state;
    return (
      props.task.ci === "running" &&
      (state === "not_started" || state === "no_change")
    );
  };
  return (
    <Show
      when={props.checks}
      fallback={
        <Show when={!denied()}>
          <p class="muted">
            {props.task.ciReason === "no_checks"
              ? detail.noChecks
              : props.task.ci
                ? detail.ciState[props.task.ci]
                : detail.checksNone}
          </p>
        </Show>
      }
    >
      {(checks) => (
        <>
          <p class="team-card-meta muted" translate="no">
            {checks().run
              ? detail.checksRun(checks().run, checks().head)
              : detail.checksHead(checks().head)}
          </p>
          <Show
            when={checks().required}
            fallback={
              <CheckList label={detail.checks} items={checks().items} />
            }
          >
            {(required) => (
              <>
                {/* What the core decides by, apart from every run it has. */}
                <h5 class="team-subhead">{detail.requiredChecks}</h5>
                <CheckList label={detail.requiredChecks} items={required()} />
                <Show when={checks().items.length > 0}>
                  <h5 class="team-subhead">{detail.checksHistory}</h5>
                  <CheckList
                    label={detail.checksHistory}
                    items={checks().items}
                  />
                </Show>
              </>
            )}
          </Show>
        </>
      )}
    </Show>
  );
}

function reviewVerdict(task: Task) {
  const verdict = task.rounds?.verdict;
  return verdict === undefined ? lastVerdict(task.reviewLog) : verdict;
}

/** The folded line of each part on a phone. */
function partLines(session: TeamSession, task: Task) {
  const log = task.reviewLog ?? legacyLog(task);
  const verdict = reviewVerdict(task);
  const rounds =
    task.rounds?.used ??
    (task.reviewLog
      ? task.reviewLog.entries.filter((entry) => entry.kind === "review").length
      : (task.review?.round ?? 0));
  const failing = failingItems(task.merge);
  const lastMessage = task.messages.at(-1);
  return {
    path: task.holder
      ? detail.pathLine(session.partyName(task.holder), text.steps[task.step])
      : text.steps[task.step],
    request: task.request?.words[0]?.text ?? task.request?.body ?? "",
    messages: asksOwner(session, task)
      ? detail.askedYou
      : lastMessage
        ? detail.messagesLine(
            task.messages.length,
            session.partyName(lastMessage.from),
          )
        : detail.messagesEmpty,
    review:
      rounds === 0
        ? detail.reviewNone
        : detail.reviewLine(
            rounds,
            verdict
              ? detail.verdictOf[verdict]
              : !task.rounds?.partPlan && task.review
                ? detail.verdict[task.review.verdict]
                : "",
            openBlocking(log ?? undefined),
            task.rounds?.partPlan
              ? detail.partPlan(task.rounds.partPlan, task.rounds.max)
              : undefined,
          ),
    checks: task.ciStanding
      ? detail.standing.short[task.ciStanding.state]
      : task.checks
        ? detail.checkStatus[task.checks.status]
        : task.ciReason === "no_checks"
          ? detail.noChecks
          : task.ci
            ? detail.ciShort[task.ci]
            : detail.checksNone,
    merge:
      failing > 0
        ? detail.failing(failing)
        : detail.mergeStatus[task.merge.status],
  };
}

/** Why the task's holder stopped, and what a refusal means for the work. */
function StopNote(props: {
  session: TeamSession;
  task: Task;
  stopped: Stopped;
}) {
  const why = () => props.stopped.why;
  const now = createStopClock(why);
  /** The role that gave out the work; the person needs no name. */
  const decides = () => {
    const from = [...props.task.handoffs]
      .reverse()
      .find(
        (handoff) =>
          handoff.to === props.task.holder &&
          (handoff.kind === "assign" || handoff.kind === "replace"),
      )?.from;
    return from && from !== "owner" ? props.session.partyName(from) : null;
  };
  return (
    <>
      <p class="task-ended" role="status">
        <Badge tone={stopTone(why())} wraps>
          {stopWords(why(), now(), props.task.step === "review")}
        </Badge>
        <Show when={!silent(why())}>
          <span class="muted">{props.stopped.at}</span>
        </Show>
      </p>
      <Show when={why()?.reason === "refused"}>
        <p class="muted">{text.stop.refusedNote(decides())}</p>
      </Show>
    </>
  );
}

type PartName =
  "close" | "path" | "request" | "messages" | "review" | "checks" | "merge";

/** The first part that needs the owner's look, open on a phone. */
function firstAttention(session: TeamSession, task: Task): PartName {
  if (task.close) return "close";
  if (holderProblem(session, task, Date.now())) return "path";
  if (asksOwner(session, task)) return "messages";
  const log = task.reviewLog ?? legacyLog(task) ?? undefined;
  if (reviewVerdict(task) === "changes" || openBlocking(log) > 0)
    return "review";
  if (
    task.checks?.status === "failed" ||
    task.ci === "failed" ||
    task.ciStanding
  )
    return "checks";
  if (task.step === "merge" && failingItems(task.merge) > 0) return "merge";
  return "path";
}

/** The step of the task: it belongs to the task, whoever holds it or nobody. */
function StepPart(props: {
  phone: boolean;
  session: TeamSession;
  task: Task;
  active: boolean;
}) {
  return (
    <Show when={props.task.strictness}>
      {(held) => (
        <TaskStrictnessPart
          phone={props.phone}
          session={props.session}
          task={props.task}
          held={held()}
          active={props.active && !isClosed(props.task)}
        />
      )}
    </Show>
  );
}

function TaskParts(props: {
  session: TeamSession;
  task: Task;
  autoMove?: boolean;
  message?: MessageAsk;
  active: boolean;
  single: boolean;
  TaskInspection?: TaskInspectionSlot;
  onOpenAgent: (agentId: string, opener: string) => void;
}) {
  const phone = createPhone();
  // Taken once: a part the owner opened or closed stays so. A message
  // opened from a search opens the thread.
  const first = untrack(() =>
    props.message ? "messages" : firstAttention(props.session, props.task),
  );
  const lines = () => partLines(props.session, props.task);
  const log = () => props.task.reviewLog;
  const verdict = () => reviewVerdict(props.task);
  return (
    <div class="task-detail-grid" data-phone={phone() ? "" : undefined}>
      <div class="task-main">
        <Show when={props.task.close}>
          {(close) => (
            <TaskPart
              phone={phone()}
              class="task-close"
              title={detail.closeTitle}
              summary={outcomeLabel(close().outcome, close().supersededBy)}
              badge={{
                tone: close().outcome === "merged" ? "ok" : "muted",
                label: outcomeLabel(close().outcome, close().supersededBy),
              }}
              open={first === "close"}
            >
              <CloseBody session={props.session} close={close()} />
            </TaskPart>
          )}
        </Show>

        <TaskPart
          phone={phone()}
          class="task-path"
          title={detail.path}
          summary={lines().path}
          open={first === "path"}
        >
          <PathSteps
            session={props.session}
            task={props.task}
            label={detail.path}
          />
          <Show when={stoppedOf(props.task)}>
            {(stopped) => (
              <StopNote
                session={props.session}
                task={props.task}
                stopped={stopped()}
              />
            )}
          </Show>
          <For
            each={props.task.queuedDispatches?.filter(
              (item) => item.state === "queued" || item.state === "refused",
            )}
          >
            {(dispatch) => (
              <p class="role-tab-notice" role="status">
                {dispatch.state === "refused"
                  ? [
                      detail.dispatchRefused,
                      dispatch.error &&
                        (reasonText(
                          dispatch.error.code,
                          dispatch.error.details,
                        ) ??
                          dispatch.error.message),
                    ]
                      .filter(Boolean)
                      .join(". ")
                  : dispatch.reason === "stopped_by_person"
                    ? detail.dispatchStoppedByPerson
                    : (waitingLetter(dispatch, props.autoMove) ??
                      (dispatch.reason === "approval_pending"
                        ? detail.dispatchApprovalPending
                        : waitingForPlan(dispatch)
                          ? taskActionCopy().queued
                          : detail.dispatchAuthorRunning))}
              </p>
            )}
          </For>
          <h5 class="team-subhead">{detail.history}</h5>
          <Show
            when={props.task.handoffs.length > 0}
            fallback={<p class="muted">{detail.historyNone}</p>}
          >
            <ol class="handoffs" aria-label={detail.history}>
              <For each={props.task.handoffs}>
                {(handoff) => (
                  <HandoffItem session={props.session} handoff={handoff} />
                )}
              </For>
            </ol>
          </Show>
        </TaskPart>

        <Show when={props.task.request}>
          <TaskPart
            phone={phone()}
            class="task-request"
            title={detail.request}
            summary={lines().request}
            open={first === "request"}
          >
            <RequestBody task={props.task} />
          </TaskPart>
        </Show>

        <TaskPart
          phone={phone()}
          class="task-messages"
          title={detail.messages}
          summary={lines().messages}
          badge={
            asksOwner(props.session, props.task)
              ? { tone: "warn", label: detail.askedYou }
              : null
          }
          open={first === "messages"}
          reveal={props.message}
        >
          <MessagesBody
            session={props.session}
            task={props.task}
            found={props.message}
          />
        </TaskPart>
      </div>

      <div class="task-status">
        <StepPart
          phone={phone()}
          session={props.session}
          task={props.task}
          active={props.active}
        />
        <TaskPart
          phone={phone()}
          class="task-review"
          title={detail.review}
          summary={lines().review}
          foldedSummary={props.task.rounds?.partPlan !== undefined}
          badge={
            verdict()
              ? {
                  tone: verdict() === "approve" ? "ok" : "danger",
                  label: detail.verdictOf[verdict() ?? "approve"],
                }
              : !props.task.rounds?.partPlan && props.task.review
                ? {
                    tone: verdictTone[props.task.review.verdict],
                    label: detail.verdict[props.task.review.verdict],
                  }
                : null
          }
          open={first === "review"}
        >
          <Show
            when={log()}
            fallback={
              <Show
                when={props.task.review}
                fallback={<p class="muted">{detail.reviewNone}</p>}
              >
                {(review) => (
                  <LegacyReview
                    session={props.session}
                    review={review()}
                    onOpenAgent={props.onOpenAgent}
                  />
                )}
              </Show>
            }
          >
            {(shown) => (
              <>
                <ReviewRoundPermission
                  session={props.session}
                  task={props.task}
                />
                <ReviewLogBody
                  actionable={props.active && !props.single}
                  session={props.session}
                  task={props.task}
                  log={shown()}
                />
              </>
            )}
          </Show>
        </TaskPart>

        <TaskPart
          phone={phone()}
          class="task-checks"
          title={detail.checks}
          summary={lines().checks}
          badge={
            props.task.checks
              ? {
                  tone: checkTone[props.task.checks.status],
                  label: detail.checkStatus[props.task.checks.status],
                }
              : null
          }
          open={first === "checks"}
        >
          <ChecksBody task={props.task} checks={props.task.checks} />
        </TaskPart>

        <TaskPart
          phone={phone()}
          class="task-merge"
          title={detail.merge}
          summary={lines().merge}
          badge={{
            tone: mergeTone[props.task.merge.status],
            label: detail.mergeStatus[props.task.merge.status],
          }}
          open={first === "merge"}
        >
          <MergeBody
            session={props.session}
            merge={props.task.merge}
            taskId={props.task.id}
            actionable={props.active && !props.single}
          />
          <Show
            when={
              props.active &&
              !props.single &&
              props.task.offers === "commit" &&
              !isClosed(props.task) &&
              !props.task.board?.archived_at &&
              props.session.team.taskActions
            }
          >
            {(actions) => (
              <TaskMergeApproval
                actions={actions()}
                session={props.session}
                task={props.task}
                TaskInspection={props.TaskInspection}
              />
            )}
          </Show>
        </TaskPart>
      </div>
    </div>
  );
}

/** What the returns left out, before anything else about the task. */
function LeftOut(props: { notDone: NonNullable<Task["notDone"]> }) {
  return (
    <Show
      when={props.notDone.items}
      fallback={<p class="muted">{detail.notDoneUnsaid}</p>}
    >
      {(items) => (
        <Show when={items().length > 0}>
          <ul class="task-left-out">
            <For each={items()}>
              {(item) => <li>{detail.notDone(item)}</li>}
            </For>
          </ul>
        </Show>
      )}
    </Show>
  );
}

function TaskBody(props: {
  session: TeamSession;
  projectId: string;
  task: Task;
  message?: MessageAsk;
  active: boolean;
  single: boolean;
  TaskInspection?: TaskInspectionSlot;
  backLabel: string;
  onBack: () => void;
  onOpenAgent: (agentId: string, opener: string) => void;
  onOpenTask: (taskId: string, opener: string) => void;
}) {
  const core = useContext(ProjectsSourceContext).core;
  const plan = usePlanRead({
    actions: () => core?.accounts() ?? null,
    projectId: () =>
      props.active && props.task.queuedDispatches?.some(waitingForPlan)
        ? props.projectId
        : undefined,
    version: () => core?.terminalClient(),
  });
  const autoMove = () => plan.result()?.plan?.auto_move;
  const titleId = createUniqueId();
  const phone = createPhone();
  const now = createStopClock(
    () => props.task.holderStop,
    () => props.task.holderWarning,
  );
  const problem = () => holderProblem(props.session, props.task, now());
  // Publishing task detail can replace the task object without reopening it.
  // A search can also open the same message again with a fresh request.
  const opening = createMemo(
    () => ({ session: props.session, key: props.task.id, ask: props.message }),
    {
      equals: (previous, next) =>
        previous.session === next.session &&
        previous.key === next.key &&
        previous.ask === next.ask,
    },
  );
  // A search result can name a message older than the newest thread page.
  createEffect(opening, ({ session, key, ask }) => {
    const finish = ask?.arrival?.finish;
    session.openTask(
      key,
      ask?.id,
      finish &&
        ((found) => {
          if (!found) finish();
        }),
    );
  });
  // After the opening read, so a page that opens reads once. While the page
  // is the one on the screen, the source reads the task again when the step
  // it counts by changes (tasks.md 7.4).
  const showing = createMemo(() => (props.active ? props.task.id : null));
  createEffect(
    () => ({ session: props.session, key: showing() }),
    ({ session, key }) => (key === null ? undefined : session.showTask(key)),
  );
  const solo = () =>
    Boolean(
      props.task.recordId &&
      !props.task.holder &&
      props.task.handoffs.length === 0 &&
      props.task.status === "waiting",
    );
  const closedLabel = () =>
    props.task.outcome
      ? outcomeLabel(props.task.outcome, props.task.close?.supersededBy ?? null)
      : text.taskStatus[props.task.status];
  return (
    <div class="team-view task-detail" aria-labelledby={titleId} role="group">
      <TeamBack label={props.backLabel} onBack={props.onBack} />
      <header class="team-view-head">
        <p class="task-id" translate="no">
          {props.task.id}
        </p>
        <h3 id={titleId} tabindex="-1" data-view-title title={props.task.title}>
          {props.task.title}
        </h3>
        <Show when={props.task.notDone}>
          {(notDone) => <LeftOut notDone={notDone()} />}
        </Show>
        <Show when={!solo()}>
          <div class="team-badges">
            <Show
              when={problem()}
              fallback={
                <Badge tone={taskTone[props.task.status]}>
                  {props.task.status === "closed"
                    ? closedLabel()
                    : props.task.status === "working"
                      ? text.board.agentWorking
                      : text.taskStatus[props.task.status]}
                </Badge>
              }
            >
              {(stop) => (
                <Badge tone={stop().tone} wraps>
                  {stop().words}
                </Badge>
              )}
            </Show>
          </div>
        </Show>
        <dl class="team-facts">
          <Show when={props.task.holder}>
            {(holder) => (
              <div>
                <dt>{detail.holder}</dt>
                <dd>
                  <PartyLink
                    session={props.session}
                    id={holder()}
                    place="holder"
                    onOpen={props.onOpenAgent}
                  />
                </dd>
              </div>
            )}
          </Show>
          <Show when={props.task.branch}>
            {(branch) => (
              <div>
                <dt>{detail.branch}</dt>
                <dd class="mono" translate="no">
                  {branch()}
                </dd>
              </div>
            )}
          </Show>
          <Show when={props.task.recordId}>
            <TaskFolder task={props.task} />
          </Show>
          <Show when={props.task.stackedOn}>
            {(below) => (
              <div>
                <dt>{detail.stackedOn}</dt>
                <dd class="mono" translate="no">
                  {below()}
                </dd>
              </div>
            )}
          </Show>
          <div>
            <dt>{detail.updated}</dt>
            <dd>{text.ago(props.task.updatedMinutes)}</dd>
          </div>
        </dl>
        <Show when={!solo()}>
          <TaskActions session={props.session} task={props.task} />
        </Show>
      </header>

      <Show
        when={
          props.active &&
          !props.single &&
          Boolean(props.task.recordId) &&
          !isClosed(props.task) &&
          !props.task.board?.archived_at &&
          props.session.team.taskActions
        }
      >
        {(actions) => (
          <TaskDispatch
            actions={actions()}
            task={props.task}
            autoMove={autoMove()}
          />
        )}
      </Show>
      <Show when={props.task.recordId && props.task.id} keyed>
        {(id) => (
          <BoardTaskDetails
            session={props.session}
            task={props.session.task(id) ?? props.task}
            onOpenTask={props.onOpenTask}
            plainDescription={solo()}
          />
        )}
      </Show>
      <Show
        when={!props.task.partial}
        fallback={
          <p class="muted" role="status">
            {detail.loading}
          </p>
        }
      >
        <Show
          when={!solo()}
          fallback={
            // A task that nobody holds yet has no path, thread or checks to
            // show, and it has its step.
            <div class="task-status">
              <StepPart
                phone={phone()}
                session={props.session}
                task={props.task}
                active={props.active}
              />
            </div>
          }
        >
          <TaskParts
            session={props.session}
            task={props.task}
            autoMove={autoMove()}
            message={props.message}
            active={props.active}
            single={props.single}
            TaskInspection={props.TaskInspection}
            onOpenAgent={props.onOpenAgent}
          />
        </Show>
      </Show>
    </div>
  );
}

/**
 * A task the team does not hold. A search finds tasks older than the board's
 * window, so its row is read by key before the view says it is gone
 * (review B19). Only the core's answer that it has no such task says so; a
 * read the connection drops goes on over the next one, and a read refused on
 * a live connection can be asked again (review B21).
 */
function TaskLookup(props: {
  session: TeamSession;
  taskId: string;
  active: boolean;
  message?: MessageAsk;
  backLabel: string;
  onBack: () => void;
}) {
  const [lookup, setLookup] = createSignal<{
    id: string;
    state: "looking" | "missing" | "failed" | "silent";
  }>();
  const [tries, setTries] = createSignal(0);
  createEffect(
    // A core-backed team asks once this connection's rows are read.
    () =>
      [
        props.taskId,
        props.session.team.ready !== false,
        props.active,
        tries(),
      ] as const,
    ([id, ready, active]) => {
      if (!ready || !active) return;
      const read = new AbortController();
      setLookup({ id, state: "looking" });
      props.session
        .findTask(id, {
          signal: read.signal,
          slow: () => setLookup({ id, state: "silent" }),
        })
        .then(
          (found) => {
            if (!found && !read.signal.aborted) {
              props.message?.arrival?.finish();
              setLookup({ id, state: "missing" });
            }
          },
          (error: unknown) => {
            if (read.signal.aborted) return;
            props.message?.arrival?.finish();
            setLookup({
              id,
              state: error instanceof CoreSilent ? "silent" : "failed",
            });
          },
        );
      return () => read.abort();
    },
  );
  const state = () => {
    const now = lookup();
    return now?.id === props.taskId ? now.state : "looking";
  };
  return (
    <div class="team-view">
      <TeamBack label={props.backLabel} onBack={props.onBack} />
      <p class="muted" tabindex="-1" data-view-title>
        {state() === "missing"
          ? text.missing
          : state() === "failed"
            ? text.taskLoadFailed
            : state() === "silent"
              ? strings.core.noCore.desktop.no_answer[0]
              : text.cards.loading}
      </p>
      <Show when={state() === "failed" || state() === "silent"}>
        <button
          type="button"
          onClick={() => {
            setTries((count) => count + 1);
          }}
        >
          {text.retry}
        </button>
      </Show>
    </div>
  );
}

export function TaskDetail(props: {
  session: TeamSession;
  projectId: string;
  taskId: string;
  active: boolean;
  single: boolean;
  TaskInspection?: TaskInspectionSlot;
  /** A message of the task to show, opened from a search. */
  message?: MessageAsk;
  backLabel: string;
  onBack: () => void;
  onOpenAgent: (agentId: string, opener: string) => void;
  onOpenTask: (taskId: string, opener: string) => void;
}) {
  return (
    <Show
      when={props.session.task(props.taskId)}
      fallback={
        <TaskLookup
          session={props.session}
          taskId={props.taskId}
          active={props.active}
          message={props.message}
          backLabel={props.backLabel}
          onBack={props.onBack}
        />
      }
    >
      {(task) => (
        <TaskBody
          session={props.session}
          projectId={props.projectId}
          task={task()}
          message={props.message}
          active={props.active}
          single={props.single}
          TaskInspection={props.TaskInspection}
          backLabel={props.backLabel}
          onBack={props.onBack}
          onOpenAgent={props.onOpenAgent}
          onOpenTask={props.onOpenTask}
        />
      )}
    </Show>
  );
}
