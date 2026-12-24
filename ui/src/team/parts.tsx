// Small pieces the team views share: status badges, the agent mark, a back
// button, text with `code` spans or with task keys, and the handoff path.
import { For, Show, type ParentProps } from "solid-js";
import { ChevronLeft } from "../components/icons";
import { initial } from "../format";
import { strings } from "../strings";
import { PartyLink } from "./PartyLink";
import { blockedStates, type TeamSession } from "./session";
import { stopTone, stopWords, warningWords } from "./stop";
import {
  isClosed,
  taskSteps,
  type Agent,
  type AgentState,
  type TaskCheckStatus,
  type MergeStatus,
  type ReviewVerdict,
  type Task,
  type TaskStatus,
  type Party,
  type TaskStep,
} from "./team-source";

const text = strings.team;

export type Tone = "ok" | "warn" | "danger" | "accent" | "muted";

export const taskTone: Record<TaskStatus, Tone> = {
  working: "accent",
  waiting: "muted",
  owner: "warn",
  returned: "warn",
  failed: "danger",
  merged: "ok",
  closed: "muted",
};

export const agentTone: Record<AgentState, Tone> = {
  working: "ok",
  reviewing: "accent",
  waiting: "muted",
  idle: "muted",
  restarting: "warn",
  stuck: "warn",
  stopped: "muted",
  limit: "warn",
  no_account: "danger",
  starting: "warn",
  paused: "muted",
};

export const checkTone: Record<TaskCheckStatus, Tone> = {
  queued: "muted",
  running: "accent",
  passed: "ok",
  failed: "danger",
  missing: "warn",
  unavailable: "muted",
};

export const verdictTone: Record<ReviewVerdict, Tone> = {
  in_progress: "accent",
  approved: "ok",
  changes: "danger",
};

export const mergeTone: Record<MergeStatus, Tone> = {
  not_ready: "muted",
  ready: "accent",
  merged: "ok",
};

/** `wraps`: words that can be longer than the place they stand in. */
export function Badge(props: {
  tone: Tone;
  wraps?: boolean;
  children: string;
}) {
  return (
    <span
      class="team-badge"
      data-tone={props.tone}
      data-wraps={props.wraps ? "" : undefined}
    >
      {props.children}
    </span>
  );
}

/** Why the task's agent cannot move it now, or what looks wrong about it. */
export function holderProblem(
  session: TeamSession,
  task: Task,
  now: number,
): { words: string; tone: Tone } | null {
  if (isClosed(task)) return null;
  // tasks.md 2.4: the holder stopped and did not return the task.
  if (task.holderEnded) {
    const why = task.holderStop ?? null;
    return {
      words: stopWords(why, now, task.step === "review"),
      tone: stopTone(why),
    };
  }
  const state = session.agent(task.holder)?.state;
  if (state && blockedStates.includes(state)) {
    const words = text.holderProblem[state as keyof typeof text.holderProblem];
    if (words) return { words, tone: "danger" };
  }
  const words = warningWords(task.holderWarning, now);
  return words ? { words, tone: "warn" } : null;
}

/** "работает", or "завис · нет вывода 47 мин" with the detail a state has. */
export function agentStateText(agent: Agent): string {
  const label = text.agentState[agent.state];
  if (agent.state === "stuck" && agent.stateMinutes !== null)
    return text.stateDetail(label, text.stuckFor(agent.stateMinutes));
  if (agent.state === "limit" && agent.limitReset)
    return text.stateDetail(label, text.limitUntil(agent.limitReset));
  if (agent.state === "paused" && agent.pausedAt)
    return text.roster.pausedAt(agent.pausedAt);
  return label;
}

export function AgentState(props: { agent: Agent }) {
  return (
    <span class="agent-state" data-tone={agentTone[props.agent.state]}>
      <span class="state-dot" aria-hidden="true" />
      <span>{agentStateText(props.agent)}</span>
    </span>
  );
}

/** A square with the agent's short name: "ПМ", "В1", "Р2". */
export function agentShort(name: string): string {
  const trimmed = name.trim();
  if ([...trimmed].length <= 3) return trimmed;
  const number = trimmed.match(/\d+$/)?.[0] ?? "";
  return `${initial(trimmed)}${number}`;
}

/** A row's name; `children` stand beside it and are read with it by `id`. */
export function AgentRowName(props: ParentProps<{ id: string; name: string }>) {
  const number = () => /\s+\d+$/.exec(props.name);
  return (
    <span id={props.id} class="agent-row-title">
      <span class="agent-row-name" title={props.name}>
        <span class="agent-row-name-text">
          {props.name.slice(0, number()?.index ?? props.name.length)}
        </span>
        <Show when={number()}>
          {(suffix) => <span class="agent-row-number">{suffix()[0]}</span>}
        </Show>
      </span>
      {props.children}
    </span>
  );
}

export function AgentMark(props: { agent: Agent; large?: boolean }) {
  return (
    <span
      class={["agent-mark", { large: props.large }]}
      data-tone={agentTone[props.agent.state]}
      aria-hidden="true"
    >
      {agentShort(props.agent.name)}
    </span>
  );
}

/** Text with `code` spans, as agents write it. */
export function RichText(props: { text: string }) {
  const parts = () => props.text.split("`");
  return (
    <For each={parts()}>
      {(part, index) =>
        index() % 2 === 1 ? <code translate="no">{part}</code> : <>{part}</>
      }
    </For>
  );
}

/** As the core names a task (docs/contracts/tasks.md 1.1): «PAY-12». */
const taskKey = /([A-Z][A-Z0-9]{0,9}-[1-9][0-9]{0,6})/;

/** Text whose task keys stay on one line: a browser breaks them at the hyphen. */
export function KeyText(props: { text: string }) {
  const parts = () => props.text.split(taskKey);
  return (
    <For each={parts()}>
      {(part, index) =>
        index() % 2 === 1 ? <span class="task-key">{part}</span> : <>{part}</>
      }
    </For>
  );
}

export function TeamBack(props: { label: string; onBack: () => void }) {
  return (
    <button type="button" class="team-back" onClick={() => props.onBack()}>
      <ChevronLeft />
      {props.label}
    </button>
  );
}

export type StepState = "done" | "current" | "next";

export function stepState(
  task: Pick<Task, "step" | "status">,
  step: TaskStep,
): StepState {
  if (task.status === "merged") return "done";
  // A task closed without a merge stopped at its step.
  if (task.status === "closed") {
    const index = taskSteps.indexOf(step);
    return index <= taskSteps.indexOf(task.step) ? "done" : "next";
  }
  const index = taskSteps.indexOf(step);
  const current = taskSteps.indexOf(task.step);
  return index < current ? "done" : index === current ? "current" : "next";
}

export function stepPosition(task: Pick<Task, "step">): string {
  return text.stepPosition(
    taskSteps.indexOf(task.step) + 1,
    taskSteps.length,
    text.steps[task.step],
  );
}

/** The handoff path drawn inside a task row; the row's text says the step. */
export function StepperInline(props: { task: Task }) {
  return (
    <span class="stepper" data-status={props.task.status} aria-hidden="true">
      <For each={taskSteps}>
        {(step) => (
          <span class="stepper-step" data-state={stepState(props.task, step)}>
            <span class="stepper-dot" />
            <span class="stepper-label">{text.steps[step]}</span>
          </span>
        )}
      </For>
    </span>
  );
}

/** Who held each step last, from the task's handoffs. */
function stepHolders(task: Task): Map<TaskStep, Party> {
  const holders = new Map<TaskStep, Party>();
  for (const handoff of task.handoffs) {
    if (handoff.to) holders.set(handoff.step, handoff.to);
  }
  return holders;
}

/** The handoff path in a task's detail: a list with the current step marked. */
export function PathSteps(props: {
  session: TeamSession;
  task: Task;
  label: string;
}) {
  const holders = () => stepHolders(props.task);
  const holderName = (step: TaskStep) => {
    const holder = holders().get(step);
    return holder ? props.session.partyName(holder) : undefined;
  };
  return (
    <ol
      class="stepper large"
      data-status={props.task.status}
      aria-label={props.label}
    >
      <For each={taskSteps}>
        {(step) => (
          <li
            class="stepper-step"
            data-step={step}
            data-state={stepState(props.task, step)}
            aria-current={
              stepState(props.task, step) === "current" ? "step" : undefined
            }
          >
            <span class="stepper-dot" aria-hidden="true" />
            <span class="stepper-label">{text.steps[step]}</span>
            {/* Under «Лид» the lead's own name would only repeat it. */}
            <Show
              when={
                stepState(props.task, step) !== "next" &&
                holderName(step) !== text.steps[step] &&
                holders().get(step)
              }
            >
              {(holder) => (
                <span class="stepper-holder">
                  <PartyLink
                    session={props.session}
                    id={holder()}
                    place={`step-${step}`}
                  />
                </span>
              )}
            </Show>
          </li>
        )}
      </For>
    </ol>
  );
}
