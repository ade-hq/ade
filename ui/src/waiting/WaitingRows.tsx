// The rows of «Ждёт вас» over all projects. A proposal, a question and a
// permission request of a role's dialogue open in place and are answered
// there, with the card and the form their own screens use. A request in a raw
// terminal, a blocked move, a change ready to merge and stuck CI open where the
// owner can act on them: the terminal, and the task with its diff and checks.
import { For, Show, createEffect, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { minutesSince } from "../core/approvals";
import { codexAsksAboutHooks } from "../core/hook-status";
import type {
  Common_TaskMail,
  Common_TaskSummary,
  Common_Terminal,
  Owner_pages_proposal,
} from "../ipc/wire.generated";
import {
  ArrowRight,
  BranchIcon,
  ChevronDown,
  InboxIcon,
  QuestionIcon,
  ShieldIcon,
  UnplugIcon,
} from "../shell/icons";
import { keepRow } from "../shell/list-place";
import { strings } from "../strings";
import {
  ManagedRequest,
  createAsksQuestion,
} from "../dialogue/ManagedApproval";
import { AnswerForm } from "../team/TaskParts";
import { ProposalCard } from "../team/ProposalCard";
import "../team/owner-pages.css";
import { NoticeMark } from "./NoticeMark";
import { answeredInDialogue, waitsSince, type Waiting } from "./waiting";
import "./waiting.css";

const text = strings.waiting;

/** Where a row leads that is not answered in place. */
export interface WaitingOpeners {
  task(projectId: string, taskKey: string): void;
  terminal(projectId: string, terminalId: string): void;
}

function RowText(props: {
  title: string;
  where: readonly (string | undefined | null | false)[];
  marked?: boolean;
}) {
  return (
    <span class="waiting-summary">
      <span class="waiting-title">{props.title}</span>
      <span class="waiting-where">
        {props.where.filter(Boolean).join(" · ")}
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
  waiting: Waiting;
  icon: JSX.Element;
  title: string;
  where: readonly (string | undefined | null | false)[];
  at: string;
  children: JSX.Element;
}) {
  const panelId = createUniqueId();
  const open = () => props.waiting.isOpen(props.id);
  return (
    <li
      class="waiting-item"
      data-waiting={props.id}
      data-open={open() ? "" : undefined}
      data-from-notice={props.waiting.isMarked(props.id) ? "" : undefined}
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
          where={props.where}
          marked={props.waiting.isMarked(props.id)}
        />
        <Since at={props.at} />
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
  where: readonly (string | undefined | null | false)[];
  at: string;
  action: string;
  onOpen: () => void;
}) {
  return (
    <li class="waiting-item" data-waiting={props.id}>
      <button
        type="button"
        class="ov-row waiting-row"
        title={`${props.title}. ${props.action}`}
        onClick={(event) => {
          keepRow(event.currentTarget);
          props.onOpen();
        }}
      >
        {props.icon}
        <RowText title={props.title} where={[...props.where, props.action]} />
        <Since at={props.at} />
        <span class="chevron" aria-hidden="true">
          <ArrowRight />
        </span>
      </button>
    </li>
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
      where={[props.project, asker(), taskKey()]}
      at={waitsSince.questions(props.mail)}
    >
      <div class="ov-question-body">
        <p class="ov-question-text">{props.mail.text}</p>
        <AnswerForm
          session={{
            answer: (_id, body) => props.waiting.answer(props.mail, body),
          }}
          questionId={props.mail.id}
          asker={asker()}
          drafts={props.waiting.answers}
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

interface PermissionProps {
  terminal: Common_Terminal;
  waiting: Waiting;
  projectId: string;
  project?: string;
  open: WaitingOpeners;
}

export function PermissionRow(props: PermissionProps) {
  return (
    <Show
      when={answeredInDialogue(props.terminal)}
      fallback={
        <LinkRow
          id={props.terminal.id}
          icon={<ShieldIcon />}
          title={
            codexAsksAboutHooks(props.terminal)
              ? text.asksAboutHooks(props.terminal.title)
              : text.asksPermission(props.terminal.title)
          }
          where={[props.project]}
          at={waitsSince.permissions(props.terminal)}
          action={text.answerInTerminal}
          onOpen={() => props.open.terminal(props.projectId, props.terminal.id)}
        />
      }
    >
      <DialoguePermission {...props} />
    </Show>
  );
}

/** Answered as in the role's dialogue, which the row opens for the rest. */
function DialoguePermission(props: PermissionProps) {
  const question = createAsksQuestion(
    () =>
      props.waiting.isOpen(props.terminal.id)
        ? undefined
        : props.waiting.client(),
    () => props.terminal,
  );
  return (
    <PanelRow
      id={props.terminal.id}
      waiting={props.waiting}
      icon={<ShieldIcon />}
      title={(question.asks() ? text.asksAnswer : text.asksPermission)(
        props.terminal.title,
      )}
      where={[props.project]}
      at={waitsSince.permissions(props.terminal)}
    >
      <div class="ov-question-body">
        <Show when={props.waiting.client()}>
          {(client) => (
            <ManagedRequest
              client={client()}
              terminal={props.terminal}
              onRequest={(request) => {
                question.heard(request);
                props.waiting.showsRequest(
                  props.terminal.id,
                  request.request_id,
                );
              }}
            />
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
  );
}

export function MoveRow(props: {
  terminal: Common_Terminal;
  projectId: string;
  project?: string;
  open: WaitingOpeners;
}) {
  return (
    <LinkRow
      id={props.terminal.id}
      icon={<UnplugIcon />}
      title={strings.terminal.role.moveBlocked(props.terminal.title)}
      where={[props.project]}
      at={waitsSince.moves(props.terminal)}
      action={strings.overview.waiting.openTerminal}
      onOpen={() => props.open.terminal(props.projectId, props.terminal.id)}
    />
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
 * else the one before it, else what `fallback` names.
 */
export function keepFocus(
  list: () => HTMLElement | undefined,
  ids: () => readonly string[],
  fallback: () => HTMLElement | null | undefined,
) {
  const rows = () => [
    ...(list()?.querySelectorAll<HTMLElement>("[data-waiting]") ?? []),
  ];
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
    if (!next && !target.hasAttribute("tabindex")) target.tabIndex = -1;
    target.focus();
  });
  return (event: Event) => {
    const row =
      event.target instanceof Element
        ? event.target.closest<HTMLElement>("[data-waiting]")
        : null;
    last = row ? { row, index: rows().indexOf(row) } : undefined;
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
