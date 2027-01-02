import { refusedStartText } from "../core/RefusedStartRows";
import { ReadWaitingMailButton } from "../core/ReadWaitingMail";
import { followInApp } from "../shell/section-list";
// The rows of «Ждёт вас» over all projects. A proposal, a question and a
// permission request of a role's dialogue open in place and are answered
// there, with the card and the form their own screens use. What else an agent
// waits with, a blocked move, a change ready to merge and stuck CI open where the
// owner can act on them: the terminal, and the task with its diff and checks.
import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { minutesSince } from "../core/approvals";
import {
  AddMakerLink,
  ErrorMessage,
  createAnswerView,
  useCore,
} from "../core/parts";
import { accountKeySettingsHref } from "../accounts/settings-link";
import type {
  Common_TaskMail,
  Common_TaskSummary,
  Common_Terminal,
  Common_Waits,
  Owner_pages_proposal,
} from "../ipc/wire.generated";
import {
  ArrowRight,
  BranchIcon,
  ChevronDown,
  InboxIcon,
  ListIcon,
  QuestionIcon,
  ReviewIcon,
  ShieldIcon,
  TerminalIcon,
  UnplugIcon,
} from "../shell/icons";
import { keepRow } from "../shell/list-place";
import { openInApp } from "../shell/section-list";
import { strings } from "../strings";
import { ManagedRequest } from "../dialogue/ManagedApproval";
import { branchRefusal, placeStep, stepName } from "../overview/strictness";
import { AnswerForm } from "../team/TaskParts";
import { ProposalCard } from "../team/ProposalCard";
import { KeyText } from "../team/parts";
import "../team/owner-pages.css";
import { moveBlockedText, waitsForTry } from "../core/moves";
import {
  letterLine,
  letterWait,
  refusedAgain,
  rowReason,
  undatedLimitWait,
  unreadOpensLetters,
  waitTitle,
} from "./agent-wait";
import { NoticeMark } from "./NoticeMark";
import type { ClaudeCopyApproval, LostProvider } from "./project-reads";
import { raisedToOwner, saysHowLong, type UnreadCase } from "./raised";
import {
  answeredInDialogue,
  waitsSince,
  type RefusedWaitingRow,
  type Waiting,
} from "./waiting";
import "./waiting.css";

const text = strings.waiting;
const strictness = strings.overview.strictness;

/** Where a row leads that is not answered in place. */
export interface WaitingOpeners {
  role(projectId: string, roleId: string): void;
  task(projectId: string, taskKey: string): void;
  terminal(projectId: string, terminalId: string, reveal?: boolean): void;
  letters(projectId: string, terminal: Common_Terminal): void;
  /** The project's own «Обзор». */
  project(projectId: string): void;
}

export function RowText(props: {
  title: string;
  /** No line is cut: an open question, or a title that ends with what the person has to know. */
  whole?: boolean;
  where: readonly (string | undefined | null | false)[];
  marked?: boolean;
  /** Of an open question: a narrow row says it in this line, not beside the text. */
  minutes?: number | false;
  /** The line says for how long already, so a narrow row does not say it again. */
  timed?: boolean;
}) {
  return (
    <span class="waiting-summary">
      <span class="waiting-title" data-whole={props.whole ? "" : undefined}>
        <KeyText text={props.title} />
      </span>
      <span class="waiting-where">
        <KeyText text={props.where.filter(Boolean).join(" · ")} />
        <Show when={typeof props.minutes === "number"}>
          {/* Empty too it gives the text the width of the time beside it. */}
          <span class="waiting-since">
            <Show when={!props.timed}>
              {" · "}
              <span>{strings.overview.ago(props.minutes as number)}</span>
            </Show>
          </span>
        </Show>
        <Show when={props.marked}>
          {" "}
          <NoticeMark />
        </Show>
      </span>
    </span>
  );
}

function Since(props: { at: string }) {
  return (
    <span class="ov-row-meta">
      {strings.overview.ago(minutesSince(props.at))}
    </span>
  );
}

/** A row whose panel opens under it. */
function PanelRow(props: {
  id: string;
  /** The wait of an agent's tab, which a notice names beside the row. */
  wait?: string;
  waiting: Waiting;
  icon: JSX.Element;
  title: string;
  /** The open row has the whole title, and its panel does not say it again. */
  whole?: boolean;
  where: readonly (string | undefined | null | false)[];
  /** `where` says for how long already. */
  timed?: boolean;
  /** Not where the core keeps no time. */
  at?: string;
  children: JSX.Element;
}) {
  const panelId = createUniqueId();
  const open = () => props.waiting.isOpen(props.id);
  const marked = () => props.waiting.isMarked(props.id, props.wait);
  return (
    <li
      class="waiting-item"
      data-waiting={props.id}
      data-open={open() ? "" : undefined}
      data-from-notice={marked() ? "" : undefined}
    >
      <button
        type="button"
        class="ov-row waiting-row"
        aria-expanded={open() ? "true" : "false"}
        aria-controls={panelId}
        title={props.title}
        onClick={() => props.waiting.setOpen(props.id, !open())}
      >
        {props.icon}
        <RowText
          title={props.title}
          whole={props.whole && open()}
          where={props.where}
          marked={marked()}
          minutes={
            props.whole &&
            open() &&
            props.at !== undefined &&
            minutesSince(props.at)
          }
          timed={props.timed}
        />
        <Show when={props.at}>{(at) => <Since at={at()} />}</Show>
        <span class="chevron" aria-hidden="true">
          <ChevronDown />
        </span>
      </button>
      <div id={panelId} class="waiting-panel" hidden={!open()}>
        <Show when={open()}>{props.children}</Show>
      </div>
    </li>
  );
}

/** A row that opens the place where it is dealt with. */
function LinkRow(props: {
  id: string;
  icon: JSX.Element;
  title: string;
  whole?: boolean;
  /** In a narrow row the small line goes on under the time: it holds whole sentences. */
  wide?: boolean;
  where: readonly (string | undefined | null | false)[];
  at: string;
  action: string;
  marked?: boolean;
  mail?: Common_Terminal;
  onOpen: () => void;
}) {
  let opener: HTMLButtonElement | undefined;
  return (
    <li
      class="waiting-item"
      data-waiting={props.id}
      data-wide={props.wide ? "" : undefined}
      data-from-notice={props.marked ? "" : undefined}
    >
      <button
        type="button"
        class="ov-row waiting-row"
        ref={(element) => (opener = element)}
        title={`${props.title}. ${props.action}`}
        onClick={(event) => {
          keepRow(event.currentTarget);
          props.onOpen();
        }}
      >
        {props.icon}
        <RowText
          title={props.title}
          whole={props.whole}
          where={[...props.where, props.action]}
          marked={props.marked}
        />
        <Since at={props.at} />
        <span class="chevron" aria-hidden="true">
          <ArrowRight />
        </span>
      </button>
      <ReadWaitingMailButton
        terminal={props.mail}
        onGone={() => opener?.focus({ preventScroll: true })}
      />
    </li>
  );
}

export function StoppedMailRow(props: {
  terminal: Common_Terminal;
  task?: string;
  role: string;
  project?: string;
  start: () => void;
}) {
  return (
    <div
      class="ov-row waiting-row waiting-stopped"
      data-waiting={props.terminal.id}
    >
      <RowText
        title={
          props.task
            ? strings.personStop.waiting(props.task)
            : text.readMail.work(props.role)
        }
        where={[props.task && props.role, props.project]}
        whole
      />
      <button type="button" class="ov-button" onClick={props.start}>
        {text.readMail.start}
      </button>
    </div>
  );
}

export function RefusedRow(props: {
  row: RefusedWaitingRow;
  project: string;
  open: WaitingOpeners;
}) {
  return (
    <LinkRow
      id={props.row.id}
      icon={<TerminalIcon />}
      title={refusedStartText(props.row.line, false)}
      where={[props.project, props.row.line.new_role?.title ?? props.row.title]}
      action={strings.refusedStart.open}
      at={props.row.line.at}
      wide
      whole
      onOpen={() => {
        const { projectId, terminalId } = props.row;
        if (terminalId) props.open.terminal(projectId, terminalId);
        else props.open.project(projectId);
      }}
    />
  );
}

export function ProposalRow(props: {
  proposal: Owner_pages_proposal;
  waiting: Waiting;
  /** Left out inside the project itself. */
  project?: string;
}) {
  const id = () => props.proposal.id;
  return (
    <PanelRow
      id={id()}
      waiting={props.waiting}
      icon={<InboxIcon />}
      title={props.proposal.title}
      where={[props.project, props.proposal.asked_by.label]}
      at={waitsSince.proposals(props.proposal)}
    >
      <Show when={props.waiting.client()}>
        {(client) => (
          <div class="owner-pages">
            <ProposalCard
              proposal={() => props.proposal}
              client={client}
              draft={props.waiting.drafts}
              pending={() => props.waiting.verdict(id())}
              setPending={(operation) =>
                props.waiting.setVerdict(id(), operation)
              }
              onChanged={() =>
                props.waiting.proposalsChanged(props.proposal.project_id)
              }
            />
          </div>
        )}
      </Show>
    </PanelRow>
  );
}

export function QuestionRow(props: {
  mail: Common_TaskMail;
  waiting: Waiting;
  project?: string;
  open: WaitingOpeners;
}) {
  const asker = () => props.waiting.asker(props.mail);
  const taskKey = () =>
    props.waiting.taskKey(props.mail.project_id, props.mail.task_id);
  return (
    <PanelRow
      id={props.mail.id}
      waiting={props.waiting}
      icon={<QuestionIcon />}
      title={props.mail.text}
      whole
      where={[
        props.project,
        asker(),
        // Whole sentences go last, after the names.
        ...(props.waiting.closedQuestion(props.mail.id)
          ? [taskKey(), strings.team.task.answer.closed]
          : [props.waiting.noAnswer(props.mail), taskKey()]),
      ]}
      timed={
        !props.waiting.closedQuestion(props.mail.id) &&
        raisedToOwner(props.mail) &&
        saysHowLong(props.mail.raised)
      }
      at={waitsSince.questions(props.mail)}
    >
      <div class="ov-question-body">
        <AnswerForm
          session={{
            answer: (_id, body, heldShown) =>
              props.waiting.answer(props.mail, body, heldShown),
            questionMail: () => props.mail,
          }}
          questionId={props.mail.id}
          asker={asker()}
        />
        <Show when={taskKey()}>
          {(key) => (
            <button
              type="button"
              class="ov-button quiet"
              onClick={(event) => {
                keepRow(event.currentTarget);
                props.open.task(props.mail.project_id, key());
              }}
            >
              {strings.overview.waiting.openTask(key())}
            </button>
          )}
        </Show>
      </div>
    </PanelRow>
  );
}

/** What a press on the row of a role that does not read opens. */
export function unreadAction(tab: Common_Terminal | undefined): string {
  return tab ? text.openLetters : text.openTask;
}

/**
 * A role that does not read what happened to its tasks opens its Letters.
 * A session from outside has no Letters panel, so its oldest event's task opens.
 */
export function UnreadRow(props: {
  row: UnreadCase;
  waiting: Waiting;
  project?: string;
  open: WaitingOpeners;
}) {
  const tab = () => props.waiting.readerTab(props.row);
  const taskKey = () =>
    props.waiting.taskKey(props.row.projectId, props.row.taskId);
  return (
    <LinkRow
      id={props.row.id}
      icon={<InboxIcon />}
      title={text.doesNotRead(props.waiting.reader(props.row), props.row.count)}
      // The count is its last word.
      whole
      where={[props.project, !tab() && taskKey()]}
      at={waitsSince.unread(props.row)}
      action={unreadAction(tab())}
      mail={tab()}
      marked={props.waiting.isMarked(props.row.id)}
      onOpen={() => {
        const { projectId } = props.row;
        const [terminal, key] = [tab(), taskKey()];
        if (terminal) props.open.letters(projectId, terminal);
        else if (key) props.open.task(projectId, key);
        else props.open.project(projectId);
      }}
    />
  );
}

interface AgentRowProps {
  terminal: Common_Terminal;
  waiting: Waiting;
  projectId: string;
  project?: string;
  open: WaitingOpeners;
}

const waitIcon: Record<Common_Waits["reason"], () => JSX.Element> = {
  permission: ShieldIcon,
  question: QuestionIcon,
  hooks_question: ShieldIcon,
  limit: UnplugIcon,
  move_blocked: UnplugIcon,
  start_unconfirmed: TerminalIcon,
  resumed_idle: TerminalIcon,
  limit_reset: TerminalIcon,
  unread: InboxIcon,
  try_failed: TerminalIcon,
  payer_changed: TerminalIcon,
  key_sign_in: ShieldIcon,
};

export function KeySignInRow(props: {
  account: string;
  terminal: Common_Terminal;
}) {
  const core = useCore();
  const account = () =>
    core
      ?.accounts()
      ?.list()
      .find(({ id }) => id === props.account);
  const program = () =>
    strings.accounts.clients[
      account()?.client ?? props.terminal.agent?.client ?? "claude_code"
    ];
  const words = strings.terminal.role;
  return (
    <LinkRow
      id={props.account}
      icon={<ShieldIcon />}
      title={text.keySignIn(account()?.label)}
      where={[`${words.keySignInRefused(program())} ${words.keySignInRepair}`]}
      whole
      wide
      at={props.terminal.waits?.since ?? props.terminal.created_at}
      action={text.openKeyAccount}
      onOpen={() => openInApp(accountKeySettingsHref(props.account))}
    />
  );
}

/**
 * What an agent's tab waits with. A request of its dialogue is answered here;
 * everything else opens the tab, where alone it can be dealt with.
 */
export function AgentRow(
  props: AgentRowProps & { wait: Common_Waits; accountWaits?: number },
) {
  const asks = () =>
    props.wait.reason === "permission" || props.wait.reason === "question";
  const unread = () => props.wait.reason === "unread";
  const opensLetters = () => unreadOpensLetters(props.wait);
  const inDialogue = () => answeredInDialogue(props.terminal);
  const action = () =>
    opensLetters()
      ? text.openLetters
      : asks() || props.wait.reason === "hooks_question"
        ? text.answerInTerminal
        : inDialogue()
          ? text.openDialogue
          : strings.overview.waiting.openTerminal;
  const Icon = () => waitIcon[props.wait.reason]();
  const title = () => {
    const count = props.accountWaits;
    if (count === undefined) return waitTitle(props.terminal, props.wait);
    return count > 1
      ? text.undatedLimit.many(count)
      : `${props.terminal.title}, ${props.project}`;
  };
  return (
    <Show
      when={asks() && inDialogue()}
      fallback={
        <LinkRow
          id={props.terminal.id}
          icon={<Icon />}
          title={title()}
          // What to do is the last word of a changed payer's row.
          whole={unread() || props.wait.reason === "payer_changed"}
          mail={unread() ? props.terminal : undefined}
          where={[
            props.accountWaits === undefined ? props.project : undefined,
            // Where the title says it, no reason under it says it again.
            refusedAgain(props.wait)
              ? undefined
              : letterWait(props.wait)
                ? letterLine(props.terminal)
                : rowReason(props.terminal, props.wait),
          ]}
          wide={
            Boolean(props.wait.paid_elsewhere) ||
            props.wait.reason === "payer_changed" ||
            undatedLimitWait(props.wait) ||
            letterWait(props.wait)
          }
          at={props.wait.since}
          action={action()}
          marked={props.waiting.isMarked(props.terminal.id, props.wait.id)}
          onOpen={() => {
            if (opensLetters())
              props.open.letters(props.projectId, props.terminal);
            else
              props.open.terminal(
                props.projectId,
                props.terminal.id,
                action() === strings.overview.waiting.openTerminal,
              );
          }}
        />
      }
    >
      {/* Answered as in the role's dialogue, which the row opens for the rest. */}
      <PanelRow
        id={props.terminal.id}
        wait={props.wait.id}
        waiting={props.waiting}
        icon={<Icon />}
        title={waitTitle(props.terminal, props.wait)}
        where={[props.project]}
        at={props.wait.since}
      >
        <div class="ov-question-body">
          <Show when={props.waiting.client()}>
            {(client) => (
              <ManagedRequest client={client()} terminal={props.terminal} />
            )}
          </Show>
          <button
            type="button"
            class="ov-button quiet"
            onClick={(event) => {
              keepRow(event.currentTarget);
              props.open.terminal(props.projectId, props.terminal.id);
            }}
          >
            {text.openDialogue}
          </button>
        </div>
      </PanelRow>
    </Show>
  );
}

export function MoveRow(props: AgentRowProps) {
  // A running agent in the managed dialogue has no terminal view: the press opens its dialogue.
  const action = () => {
    const { state } = props.terminal;
    const running = state !== "exited" && state !== "lost";
    return running && answeredInDialogue(props.terminal)
      ? text.openDialogue
      : strings.overview.waiting.openTerminal;
  };
  return (
    <LinkRow
      id={props.terminal.id}
      icon={<UnplugIcon />}
      title={moveBlockedText(props.terminal)}
      // The time of the next try is its last word.
      whole={waitsForTry(props.terminal)}
      where={[props.project]}
      at={waitsSince.moves(props.terminal)}
      action={action()}
      marked={props.waiting.isMarked(
        props.terminal.id,
        props.terminal.account_move_blocked?.block_id,
      )}
      onOpen={() =>
        props.open.terminal(
          props.projectId,
          props.terminal.id,
          action() === strings.overview.waiting.openTerminal,
        )
      }
    />
  );
}

export function ClaudeCopyRow(props: {
  row: ClaudeCopyApproval;
  waiting: Waiting;
  project?: string;
}) {
  const planHref = () =>
    `/?project=${encodeURIComponent(props.row.projectId)}&tab=settings#project-account-plan`;
  const words = strings.accounts.choice;
  const [state, setState] = createSignal<"sending" | "failed">();
  const answer = async (allowed: boolean) => {
    if (state() === "sending") return;
    setState("sending");
    try {
      await props.waiting.answerCopyApproval(props.row, allowed);
      setState(undefined);
    } catch {
      setState("failed");
    }
  };
  return (
    <PanelRow
      id={props.row.id}
      waiting={props.waiting}
      icon={<ShieldIcon />}
      title={words.claudeCopyAsk(props.waiting.copyLabels(props.row))}
      whole
      where={[props.project]}
    >
      <div class="account-choice-buttons">
        <button
          type="button"
          class="ov-button primary"
          disabled={state() === "sending"}
          onClick={() => void answer(true)}
        >
          {words.claudeCopyAllow}
        </button>
        <button
          type="button"
          class="ov-button quiet"
          disabled={state() === "sending"}
          onClick={() => void answer(false)}
        >
          {words.claudeCopyDecline}
        </button>
        <a
          href={planHref()}
          onClick={(event) => followInApp(event, planHref())}
        >
          {strings.overview.limits.projectAccounts}
        </a>
      </div>
      <Show when={state() === "failed"}>
        <p role="alert">{strings.windowClose.saveFailed}</p>
      </Show>
    </PanelRow>
  );
}

/**
 * What a return left out. The press stands under the whole list: a cut line
 * would be cleared by somebody who has not read it.
 */
export function NotDoneRow(props: {
  task: Common_TaskSummary;
  waiting: Waiting;
  project?: string;
  open: WaitingOpeners;
}) {
  const items = () => props.task.not_done?.items ?? [];
  const [press, setPress] = createSignal<"sending" | "failed">();
  const seen = async () => {
    if (press() === "sending") return;
    setPress("sending");
    try {
      await props.waiting.seenNotDone(props.task);
      setPress(undefined);
    } catch {
      setPress("failed");
    }
  };
  return (
    <PanelRow
      id={props.task.id}
      waiting={props.waiting}
      icon={<ListIcon />}
      title={items()[0] ?? props.task.title}
      whole
      where={[
        props.project,
        props.task.key,
        !props.waiting.isOpen(props.task.id) &&
          items().length > 1 &&
          text.andMore(items().length - 1),
      ]}
      at={waitsSince.notDone(props.task)}
    >
      <div class="ov-question-body">
        <Show when={items().length > 1}>
          <ul class="waiting-left-out">
            <For each={items().slice(1)}>{(item) => <li>{item}</li>}</For>
          </ul>
        </Show>
        <div class="waiting-left-out-actions">
          <button
            type="button"
            class="ov-button"
            aria-disabled={press() === "sending" ? "true" : undefined}
            onClick={() => void seen()}
          >
            {text.seen}
          </button>
          <button
            type="button"
            class="ov-button quiet"
            onClick={(event) => {
              keepRow(event.currentTarget);
              props.open.task(props.task.project_id, props.task.key);
            }}
          >
            {strings.overview.waiting.openTask(props.task.key)}
          </button>
        </div>
        <Show when={press() === "failed"}>
          <p role="alert">{text.seenFailed}</p>
        </Show>
      </div>
    </PanelRow>
  );
}

/**
 * A project whose tasks nobody can review, since the second provider is gone.
 * One row for all its steps: one account ends it for each of them.
 */
export function StrictnessRow(props: {
  row: LostProvider;
  waiting: Waiting;
  project?: string;
  open: WaitingOpeners;
}) {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<{ cause: unknown } | null>(null);
  const answer = createAnswerView(error, busy);
  const places = () => props.row.places;
  let body: HTMLDivElement | undefined;
  const noteFocus = keepFocus(
    () => body,
    () => places().map(({ branch }) => branch ?? ""),
    () => undefined,
    ".waiting-place",
  );
  const setUsual = async (branch: string | null) => {
    if (busy()) return;
    answer.pressed(branch ?? "");
    setBusy(true);
    setError(null);
    try {
      await props.waiting.setUsual(props.row.id, branch);
    } catch (cause) {
      setError({ cause });
    } finally {
      setBusy(false);
    }
  };
  return (
    <PanelRow
      id={props.row.id}
      waiting={props.waiting}
      icon={<ReviewIcon />}
      title={strictness.lost}
      whole
      where={[
        props.project,
        ...(props.waiting.isOpen(props.row.id)
          ? []
          : [
              ...places().slice(0, 1).map(placeStep),
              places().length > 1 && text.andMore(places().length - 1),
            ]),
      ]}
    >
      <div
        class="ov-question-body"
        ref={(element) => (body = element)}
        onFocusIn={noteFocus}
        // Safari gives a pressed button no focus.
        onClick={noteFocus}
      >
        <For each={places()} keyed={({ branch }) => branch}>
          {(place) => (
            <div class="waiting-place">
              <p>
                {place().branch === null
                  ? strictness.saidProject(stepName(place().strictness.step))
                  : `${placeStep(place())}.`}
              </p>
              <button
                type="button"
                class="ov-button"
                aria-disabled={busy() ? "true" : undefined}
                onClick={() => void setUsual(place().branch)}
              >
                {strictness.setUsual}
              </button>
              <Show when={answer.at(place().branch ?? "") && error()}>
                {(failure) => (
                  <ErrorMessage
                    error={failure().cause}
                    place={answer.place}
                    texts={branchRefusal(place().branch)}
                  />
                )}
              </Show>
            </div>
          )}
        </For>
        <div class="waiting-left-out-actions">
          <AddMakerLink />
          <button
            type="button"
            class="ov-button quiet"
            onClick={(event) => {
              keepRow(event.currentTarget);
              props.open.project(props.row.id);
            }}
          >
            {text.now.openProject}
          </button>
        </div>
      </div>
    </PanelRow>
  );
}

export function MergeRow(props: {
  task: Common_TaskSummary;
  project?: string;
  open: WaitingOpeners;
}) {
  return (
    <LinkRow
      id={props.task.id}
      icon={<BranchIcon />}
      title={`${props.task.key} · ${props.task.title}`}
      where={[props.project]}
      at={waitsSince.merges(props.task)}
      action={text.openTask}
      onOpen={() => props.open.task(props.task.project_id, props.task.key)}
    />
  );
}

export function CiRow(props: {
  task: Common_TaskSummary;
  project?: string;
  open: WaitingOpeners;
}) {
  const needs = () => text.ciNeeds[props.task.ci_standing?.state ?? "failed"];
  return (
    <LinkRow
      id={props.task.id}
      icon={<BranchIcon />}
      title={`${props.task.key} · ${props.task.title}`}
      where={[props.project, needs()]}
      at={waitsSince.ci(props.task)}
      action={text.openTask}
      onOpen={() => props.open.task(props.task.project_id, props.task.key)}
    />
  );
}

/** A list that did not answer, with a way to ask again. */
export function ReadFailed(props: { said: string; onRetry: () => void }) {
  return (
    <div class="waiting-failed" role="alert">
      <p>{props.said}</p>
      <button type="button" class="ov-button" onClick={() => props.onRetry()}>
        {text.retry}
      </button>
    </div>
  );
}

/**
 * Keeps the keyboard in the list: when the row that had the focus leaves,
 * answered here or in another window, the row now in its place takes it,
 * else the one before it, else what `fallback` names. `row` tells what a row
 * of the list is.
 */
export function keepFocus(
  list: () => HTMLElement | undefined,
  ids: () => readonly string[],
  fallback: () => HTMLElement | null | undefined,
  row = "[data-waiting]",
) {
  const rows = () => [...(list()?.querySelectorAll<HTMLElement>(row) ?? [])];
  let last: { row: HTMLElement; index: number } | undefined;
  createEffect(ids, () => {
    if (!last) return;
    if (last.row.isConnected) {
      // A row above it may have left.
      last.index = rows().indexOf(last.row);
      return;
    }
    const { index } = last;
    last = undefined;
    const active = document.activeElement;
    if (active && active !== document.body) return;
    const left = rows();
    const next = left[Math.min(index, left.length - 1)];
    const target = next?.querySelector<HTMLElement>("button") ?? fallback();
    if (!target) return;
    // A heading takes the focus only so; a button stays in the Tab order.
    if (target.tabIndex < 0) target.tabIndex = -1;
    target.focus();
  });
  return (event: Event) => {
    const left =
      event.target instanceof Element
        ? event.target.closest<HTMLElement>(row)
        : null;
    last = left ? { row: left, index: rows().indexOf(left) } : undefined;
  };
}

/** Rows by id, so an open one keeps what is typed while the list changes. */
export function Rows<T extends { id: string }>(props: {
  rows: readonly T[];
  label: string;
  children: (row: () => T) => JSX.Element;
}) {
  return (
    <ul class="ov-rows waiting-rows" aria-label={props.label}>
      <For each={props.rows} keyed={(row) => row.id}>
        {(row) => props.children(row)}
      </For>
    </ul>
  );
}
