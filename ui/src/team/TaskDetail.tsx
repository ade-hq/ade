// A task's detail: where it is on its path and who handed it to whom, the
// review, the checks and the merge, and what the agents wrote each other.
import { For, Show, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { strings } from "../strings";
import {
  Badge,
  type Tone,
  PathSteps,
  RichText,
  TeamBack,
  checkTone,
  holderProblem,
  mergeTone,
  taskTone,
  verdictTone,
} from "./parts";
import type { TeamSession } from "./session";
import type {
  Checks,
  Handoff,
  Merge,
  Party,
  Review,
  Task,
  TaskMessage,
} from "./team-source";

const text = strings.team;
const detail = text.task;

/**
 * An agent's name as a control that opens the agent's live view. `place`
 * tells it apart from another control for the same agent in this view.
 */
function AgentLink(props: {
  session: TeamSession;
  id: Party;
  place: "holder" | "reviewer";
  onOpen: (agentId: string, opener: string) => void;
}) {
  return (
    <Show
      when={props.session.agent(props.id)}
      fallback={<span>{props.session.partyName(props.id)}</span>}
    >
      {(agent) => (
        <button
          type="button"
          class="team-link"
          data-opener={`${props.place}:${agent().id}`}
          onClick={() =>
            props.onOpen(agent().id, `${props.place}:${agent().id}`)
          }
        >
          {agent().name}
        </button>
      )}
    </Show>
  );
}

function Card(props: {
  title: string;
  badge?: { tone: Tone; label: string };
  class: string;
  children: JSX.Element;
}) {
  const titleId = createUniqueId();
  return (
    <section class={["team-card", props.class]} aria-labelledby={titleId}>
      <div class="team-card-head">
        <h4 id={titleId}>{props.title}</h4>
        <Show when={props.badge}>
          {(badge) => <Badge tone={badge().tone}>{badge().label}</Badge>}
        </Show>
      </div>
      {props.children}
    </section>
  );
}

function HandoffItem(props: { session: TeamSession; handoff: Handoff }) {
  /** "ПМ → Лид"; a replacement keeps the role: "Воркер 1: новая сессия". */
  const who = () => {
    const { from, to, kind } = props.handoff;
    if (kind === "replace" && to === from)
      return detail.newSession(props.session.partyName(from));
    const target = to ? props.session.partyName(to) : detail.mergedInto;
    return `${props.session.partyName(from)} → ${target}`;
  };
  return (
    <li class="handoff" data-kind={props.handoff.kind}>
      <span class="handoff-time" translate="no">
        {props.handoff.at}
      </span>
      <span class="handoff-body">
        <span class="handoff-who">{who()}</span>
        <Show when={props.handoff.kind !== "assign"}>
          <Badge
            tone={
              props.handoff.kind === "return"
                ? "warn"
                : props.handoff.kind === "merge"
                  ? "ok"
                  : "accent"
            }
          >
            {detail.handoff[props.handoff.kind]}
          </Badge>
        </Show>
        <span class="handoff-note">{props.handoff.note}</span>
      </span>
    </li>
  );
}

function MessageItem(props: { session: TeamSession; message: TaskMessage }) {
  return (
    <li class="message">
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
      <p class="message-text">
        <RichText text={props.message.text} />
      </p>
    </li>
  );
}

function ReviewCard(props: {
  session: TeamSession;
  review: Review | null;
  onOpenAgent: (agentId: string, opener: string) => void;
}) {
  return (
    <Card
      class="task-review"
      title={detail.review}
      badge={
        props.review
          ? {
              tone: verdictTone[props.review.verdict],
              label: detail.verdict[props.review.verdict],
            }
          : undefined
      }
    >
      <Show
        when={props.review}
        fallback={<p class="muted">{detail.reviewNone}</p>}
      >
        {(review) => (
          <>
            <p class="team-card-meta">
              <AgentLink
                session={props.session}
                id={review().reviewer}
                place="reviewer"
                onOpen={props.onOpenAgent}
              />
              <span class="muted">{text.tasks.round(review().round)}</span>
            </p>
            <Show
              when={review().findings.length > 0}
              fallback={<p class="muted">{detail.noFindings}</p>}
            >
              <ul class="findings" aria-label={detail.findings}>
                <For each={review().findings}>
                  {(finding) => (
                    <li class="finding" data-severity={finding.severity}>
                      <span class="finding-head">
                        <span class="finding-id" translate="no">
                          {finding.id}
                        </span>
                        <Badge
                          tone={
                            finding.severity === "blocking" ? "danger" : "muted"
                          }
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
        )}
      </Show>
    </Card>
  );
}

function ChecksCard(props: { checks: Checks | null }) {
  return (
    <Card
      class="task-checks"
      title={detail.checks}
      badge={
        props.checks
          ? {
              tone: checkTone[props.checks.status],
              label: detail.checkStatus[props.checks.status],
            }
          : undefined
      }
    >
      <Show
        when={props.checks}
        fallback={<p class="muted">{detail.checksNone}</p>}
      >
        {(checks) => (
          <>
            <p class="team-card-meta muted" translate="no">
              {detail.checksRun(checks().run, checks().head)}
            </p>
            <ul class="checks" aria-label={detail.checks}>
              <For each={checks().items}>
                {(item) => (
                  <li class="check" data-status={item.status}>
                    <span class="check-name" translate="no">
                      {item.name}
                    </span>
                    <Badge tone={checkTone[item.status]}>
                      {detail.checkItem[item.status]}
                    </Badge>
                    <span class="check-detail">{item.detail}</span>
                  </li>
                )}
              </For>
            </ul>
          </>
        )}
      </Show>
    </Card>
  );
}

function MergeCard(props: { merge: Merge }) {
  return (
    <Card
      class="task-merge"
      title={detail.merge}
      badge={{
        tone: mergeTone[props.merge.status],
        label: detail.mergeStatus[props.merge.status],
      }}
    >
      <p>{props.merge.note ?? detail.mergeNote[props.merge.status]}</p>
      <Show when={props.merge.commit}>
        {(commit) => (
          <p class="team-card-meta muted" translate="no">
            {detail.mergeCommit(commit())}
          </p>
        )}
      </Show>
    </Card>
  );
}

function TaskBody(props: {
  session: TeamSession;
  task: Task;
  backLabel: string;
  onBack: () => void;
  onOpenAgent: (agentId: string, opener: string) => void;
}) {
  const titleId = createUniqueId();
  const problem = () => holderProblem(props.session, props.task);
  return (
    <div class="team-view task-detail" aria-labelledby={titleId} role="group">
      <TeamBack label={props.backLabel} onBack={props.onBack} />
      <header class="team-view-head">
        <p class="task-id" translate="no">
          {props.task.id}
        </p>
        <h3 id={titleId} tabindex="-1" data-view-title>
          {props.task.title}
        </h3>
        <div class="team-badges">
          <Badge tone={taskTone[props.task.status]}>
            {text.taskStatus[props.task.status]}
          </Badge>
          <Show when={problem()}>
            {(label) => <Badge tone="danger">{label()}</Badge>}
          </Show>
        </div>
        <dl class="team-facts">
          <Show when={props.task.holder}>
            {(holder) => (
              <div>
                <dt>{detail.holder}</dt>
                <dd>
                  <AgentLink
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
          <div>
            <dt>{detail.updated}</dt>
            <dd>{text.ago(props.task.updatedMinutes)}</dd>
          </div>
        </dl>
      </header>

      <div class="task-detail-grid">
        <Card class="task-path" title={detail.path}>
          <PathSteps
            session={props.session}
            task={props.task}
            label={detail.path}
          />
          <h5 class="team-subhead">{detail.history}</h5>
          <ol class="handoffs" aria-label={detail.history}>
            <For each={props.task.handoffs}>
              {(handoff) => (
                <HandoffItem session={props.session} handoff={handoff} />
              )}
            </For>
          </ol>
        </Card>

        <div class="task-status">
          <ReviewCard
            session={props.session}
            review={props.task.review}
            onOpenAgent={props.onOpenAgent}
          />
          <ChecksCard checks={props.task.checks} />
          <MergeCard merge={props.task.merge} />
        </div>

        <Card class="task-messages" title={detail.messages}>
          <Show
            when={props.task.messages.length > 0}
            fallback={<p class="muted">{detail.messagesEmpty}</p>}
          >
            <ol class="thread" aria-label={detail.messages}>
              <For each={props.task.messages}>
                {(message) => (
                  <MessageItem session={props.session} message={message} />
                )}
              </For>
            </ol>
          </Show>
        </Card>
      </div>
    </div>
  );
}

export function TaskDetail(props: {
  session: TeamSession;
  taskId: string;
  backLabel: string;
  onBack: () => void;
  onOpenAgent: (agentId: string, opener: string) => void;
}) {
  return (
    <Show
      when={props.session.task(props.taskId)}
      fallback={
        <div class="team-view">
          <TeamBack label={props.backLabel} onBack={props.onBack} />
          <p class="muted" tabindex="-1" data-view-title>
            {text.missing}
          </p>
        </div>
      }
    >
      {(task) => (
        <TaskBody
          session={props.session}
          task={task()}
          backLabel={props.backLabel}
          onBack={props.onBack}
          onOpenAgent={props.onOpenAgent}
        />
      )}
    </Show>
  );
}
