// The project's agents: role, client and model, account, state and what each
// one does now. A row opens the agent's live view. «Добавить роль» opens the
// role form (ADE-10m); a standing role's row also pauses, resumes and removes
// it after a confirmation that lists what will happen. A removed role leaves
// the list and keeps its history under «Убранные роли».
import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import { ClientName } from "../clients/ClientMark";
import { modelIdAttributes } from "../clients/model-name";
import { teamClientIcon } from "../clients/marks";
import { Bar, usageTone } from "../overview/parts";
import { PlusIcon } from "../shell/icons";
import { strings } from "../strings";
import { ChevronRight, PlayIcon, StopIcon } from "./icons";
import { AgentMark, AgentState } from "./parts";
import { AccountChoices } from "./RoleForm";
import { forecast, nothingPlanned, roomiestAccount } from "./roles";
import {
  canPause,
  canRemove,
  clientModel,
  isExhausted,
  type TeamSession,
} from "./session";
import type { Agent, RemovedRole } from "./team-source";

const text = strings.team;
const actions = text.roleActions;

type RoleAction = "pause" | "resume" | "remove";

interface Pending {
  action: RoleAction;
  agentId: string;
}

function AgentRow(props: {
  session: TeamSession;
  agent: Agent;
  opener: string;
  onOpen: (agentId: string, opener: string) => void;
}) {
  const nameId = createUniqueId();
  const detailsId = createUniqueId();
  const modelId = createUniqueId();
  const task = () => props.session.task(props.agent.taskId);
  return (
    <button
      type="button"
      class="agent-row"
      data-opener={props.opener}
      data-state={props.agent.state}
      aria-labelledby={nameId}
      aria-describedby={
        props.agent.model ? `${detailsId} ${modelId}` : detailsId
      }
      onClick={() => props.onOpen(props.agent.id, props.opener)}
    >
      <AgentMark agent={props.agent} />
      <span id={nameId} class="agent-row-name" title={props.agent.name}>
        {props.agent.name}
      </span>
      <span id={detailsId} class="agent-row-details">
        <span class="agent-row-model" {...modelIdAttributes(props.agent.model)}>
          <ClientName client={teamClientIcon[props.agent.client]}>
            {clientModel(props.agent)}
          </ClientName>
        </span>
        <span
          class="agent-row-account"
          data-missing={props.agent.account === null ? "" : undefined}
          translate="no"
        >
          {props.agent.account ?? text.noAccount}
        </span>
        <span class="agent-row-state">
          <AgentState agent={props.agent} />
        </span>
        <span class="agent-row-task">
          <Show when={task()} fallback={props.agent.activity}>
            {(current) => (
              <>
                <span class="task-id" translate="no">
                  {current().id}
                </span>{" "}
                {current().title}
              </>
            )}
          </Show>
        </span>
      </span>
      <span class="agent-row-open">
        <ChevronRight />
      </span>
      <Show when={props.agent.model}>
        {(model) => (
          <span id={modelId} hidden>
            {model()}
          </span>
        )}
      </Show>
    </button>
  );
}

/** «⋯» beside a role's row and, open, its pause, resume and remove. */
function RoleManage(props: {
  agent: Agent;
  open: boolean;
  onToggle: () => void;
  onAsk: (action: RoleAction, button: HTMLButtonElement) => void;
}) {
  const panelId = createUniqueId();
  const paused = () => props.agent.state === "paused";
  return (
    <>
      <button
        type="button"
        class="icon-button role-manage"
        aria-label={text.roster.manage(props.agent.name)}
        aria-expanded={props.open ? "true" : "false"}
        aria-controls={panelId}
        data-role-toggle={props.agent.id}
        onClick={() => props.onToggle()}
      >
        <span class="role-manage-dots" aria-hidden="true">
          ⋯
        </span>
      </button>
      <div
        id={panelId}
        class="role-manage-panel"
        role="group"
        aria-label={text.roster.manage(props.agent.name)}
        hidden={!props.open}
      >
        <p class="role-hint">
          {paused() ? text.roster.pausedHint : text.roster.pauseHint}
        </p>
        <div class="role-manage-actions">
          <Show
            when={paused()}
            fallback={
              <button
                type="button"
                class="agent-control"
                data-role-action={`pause:${props.agent.id}`}
                onClick={(event) => props.onAsk("pause", event.currentTarget)}
              >
                <StopIcon />
                {actions.pause}
              </button>
            }
          >
            <button
              type="button"
              class="agent-control"
              data-suggested=""
              data-role-action={`resume:${props.agent.id}`}
              onClick={(event) => props.onAsk("resume", event.currentTarget)}
            >
              <PlayIcon />
              {actions.resume}
            </button>
          </Show>
          <Show when={canRemove(props.agent)}>
            <button
              type="button"
              class="agent-control"
              data-role-action={`remove:${props.agent.id}`}
              onClick={(event) => props.onAsk("remove", event.currentTarget)}
            >
              {actions.remove}
            </button>
          </Show>
        </div>
        <Show when={!canRemove(props.agent)}>
          <p class="role-hint">{text.roster.leadStays}</p>
        </Show>
      </div>
    </>
  );
}

/** The steps a confirmation lists, in the order they run. */
function steps(action: RoleAction): { what: string; by: string }[] {
  const by = text.roleForm.by;
  switch (action) {
    case "pause":
      return [
        { what: actions.unwatch, by: by.ade },
        { what: actions.mark, by: by.pm },
        { what: actions.close, by: by.ade },
      ];
    case "remove":
      return [
        { what: actions.unwatch, by: by.ade },
        { what: actions.unlist, by: by.pm },
        { what: actions.close, by: by.ade },
      ];
    case "resume":
      return [
        { what: actions.restore, by: by.ade },
        { what: actions.unmark, by: by.pm },
        { what: actions.watch, by: by.ade },
      ];
  }
}

/** The confirmation of a role action: what happens, in order, and its price. */
function RoleConfirm(props: {
  session: TeamSession;
  pending: Pending;
  titleId: string;
  textId: string;
  onDone: (action: RoleAction, agentId: string) => void;
  onCancel: () => void;
}) {
  const agent = () => props.session.agent(props.pending.agentId);
  const accountName = createUniqueId();
  const options = () => ({
    accounts: props.session.team.accounts,
    models: props.session.team.models,
    costs: props.session.team.costs ?? [],
  });
  // «Снять паузу» offers the role's account, or the roomiest if it is spent.
  const [account, setAccount] = createSignal<string | null>(() => {
    const current = agent();
    if (!current) return null;
    const own = props.session.team.accounts.find(
      (item) => item.name === current.account,
    );
    return own && !isExhausted(own)
      ? own.name
      : roomiestAccount(options(), current.client, nothingPlanned);
  });
  const outlook = createMemo(() => {
    const current = agent();
    return current
      ? forecast(
          options(),
          { client: current.client, model: current.model, account: account() },
          nothingPlanned,
        )
      : null;
  });
  const blocked = () =>
    props.pending.action === "resume" && outlook()?.room === "none";
  const title = () => {
    const name = agent()?.name ?? "";
    switch (props.pending.action) {
      case "pause":
        return actions.pauseTitle(name);
      case "resume":
        return actions.resumeTitle(name);
      case "remove":
        return actions.removeTitle(name);
    }
  };
  const task = () => props.session.task(agent()?.taskId ?? null);

  return (
    <form
      class="team-dialog-body role-confirm"
      onSubmit={(event) => {
        event.preventDefault();
        if (blocked()) return;
        const id = props.pending.agentId;
        if (props.pending.action === "pause") props.session.pauseRole(id);
        if (props.pending.action === "resume")
          props.session.resumeRole(id, account());
        if (props.pending.action === "remove") props.session.removeRole(id);
        props.onDone(props.pending.action, id);
      }}
    >
      <h4 id={props.titleId}>{title()}</h4>
      <p id={props.textId}>
        {props.pending.action === "pause"
          ? actions.pauseText
          : props.pending.action === "resume"
            ? actions.resumeText
            : actions.removeText}
      </p>
      <Show when={props.pending.action === "pause" && task()}>
        {(current) => <p>{actions.holdsTask(current().id)}</p>}
      </Show>
      <Show when={props.pending.action === "pause" && agent()?.role === "lead"}>
        <p class="role-warning">{actions.leadPause}</p>
      </Show>

      <section class="role-plan" aria-label={actions.steps}>
        <h5>{actions.steps}</h5>
        <ol class="role-steps">
          <For each={steps(props.pending.action)}>
            {(step) => (
              <li>
                <span>{step.what}</span>
                <span class="role-step-by">{step.by}</span>
              </li>
            )}
          </For>
        </ol>
        <Show when={props.pending.action !== "resume"}>
          <p class="role-hint">{actions.order}</p>
        </Show>
      </section>

      <Show when={props.pending.action === "resume" && agent()}>
        {(current) => (
          <section class="role-cost" aria-label={text.roleForm.cost}>
            <h5>{text.roleForm.cost}</h5>
            <fieldset class="role-field">
              <legend>{text.roleForm.account}</legend>
              <AccountChoices
                name={accountName}
                accounts={props.session.team.accounts.filter(
                  (item) => item.client === current().client,
                )}
                selected={account()}
                planned={nothingPlanned}
                onSelect={setAccount}
              />
            </fieldset>
            <Show when={outlook()}>
              {(seen) => (
                <>
                  <p
                    class="role-cost-model"
                    {...modelIdAttributes(current().model)}
                  >
                    <span class="role-cost-strong">
                      <ClientName client={teamClientIcon[current().client]}>
                        {clientModel(current())}
                      </ClientName>
                    </span>
                  </p>
                  <Show when={seen().account && seen().after !== null}>
                    <p>
                      {text.roleForm.week(
                        seen().account?.name ?? "",
                        seen().before ?? 0,
                        Math.min(100, seen().after ?? 0),
                      )}
                    </p>
                    <Bar
                      value={seen().after ?? 0}
                      tone={usageTone(seen().after ?? 0)}
                    />
                  </Show>
                  <p>
                    <Show
                      when={seen().cost}
                      fallback={text.roleForm.moneyUnknown}
                    >
                      {(cost) => text.roleForm.money(cost().usd7d)}
                    </Show>
                  </p>
                  <p class="role-hint">{text.roleForm.idle}</p>
                  <Show when={seen().room === "none" && seen().account}>
                    {(spent) => (
                      <p class="role-warning">
                        {text.roleForm.noRoom(
                          spent().name,
                          spent().reset ?? null,
                        )}
                      </p>
                    )}
                  </Show>
                </>
              )}
            </Show>
          </section>
        )}
      </Show>

      <Show when={props.pending.action === "remove"}>
        <p>{actions.removeBack}</p>
      </Show>
      <Show when={props.pending.action === "pause"}>
        <p class="role-hint">{actions.notMember}</p>
      </Show>
      <p class="team-dialog-note">{text.confirm.note}</p>
      <div class="team-dialog-actions">
        <button type="button" autofocus onClick={() => props.onCancel()}>
          {text.confirm.cancel}
        </button>
        <button
          type="submit"
          class="team-confirm"
          disabled={blocked()}
          data-danger={props.pending.action === "remove" ? "" : undefined}
        >
          {props.pending.action === "pause"
            ? actions.confirmPause
            : props.pending.action === "resume"
              ? actions.confirmResume
              : actions.confirmRemove}
        </button>
      </div>
    </form>
  );
}

function RemovedRoles(props: {
  roles: readonly RemovedRole[];
  open: boolean;
  onToggle: () => void;
  onOpen: (agentId: string, opener: string) => void;
}) {
  const listId = createUniqueId();
  return (
    <div class="removed-roles">
      <button
        type="button"
        class="team-more"
        aria-expanded={props.open ? "true" : "false"}
        aria-controls={listId}
        data-removed-toggle=""
        onClick={() => props.onToggle()}
      >
        {text.roster.removed}{" "}
        <span class="count">{strings.number(props.roles.length)}</span>
      </button>
      <ul
        id={listId}
        class="roster"
        aria-label={text.roster.removed}
        hidden={!props.open}
      >
        <For each={props.roles}>
          {(entry) => {
            const nameId = createUniqueId();
            const detailsId = createUniqueId();
            const modelId = createUniqueId();
            const opener = `removed:${entry.agent.id}`;
            return (
              <li>
                <button
                  type="button"
                  class="agent-row removed-row"
                  data-opener={opener}
                  aria-labelledby={nameId}
                  aria-describedby={
                    entry.agent.model ? `${detailsId} ${modelId}` : detailsId
                  }
                  onClick={() => props.onOpen(entry.agent.id, opener)}
                >
                  <AgentMark agent={entry.agent} />
                  <span
                    id={nameId}
                    class="agent-row-name"
                    title={entry.agent.name}
                  >
                    {entry.agent.name}
                  </span>
                  <span id={detailsId} class="agent-row-details">
                    <span
                      class="agent-row-model"
                      {...modelIdAttributes(entry.agent.model)}
                    >
                      <ClientName client={teamClientIcon[entry.agent.client]}>
                        {clientModel(entry.agent)}
                      </ClientName>
                    </span>
                    <span class="agent-row-state">
                      {text.roster.removedAt(entry.removedAt)}
                    </span>
                  </span>
                  <span class="agent-row-open">
                    <ChevronRight />
                  </span>
                  <Show when={entry.agent.model}>
                    {(model) => (
                      <span id={modelId} hidden>
                        {model()}
                      </span>
                    )}
                  </Show>
                </button>
              </li>
            );
          }}
        </For>
      </ul>
    </div>
  );
}

export function Roster(props: {
  session: TeamSession;
  onOpenAgent: (agentId: string, opener: string) => void;
  onAddRole: (opener: string) => void;
}) {
  const titleId = createUniqueId();
  const dialogTitleId = createUniqueId();
  const dialogTextId = createUniqueId();
  const agents = () => props.session.team.agents;
  const columns = text.roster.columns;
  const [openRow, setOpenRow] = createSignal<string | null>(null);
  const [pending, setPending] = createSignal<Pending | null>(null);
  const [removedOpen, setRemovedOpen] = createSignal(false);
  let dialog: HTMLDialogElement | undefined;
  let section: HTMLElement | undefined;
  let opener: HTMLElement | null = null;
  /** Where focus goes once the dialog closes after an action. */
  let after: string | null = null;

  const ask = (action: RoleAction, agentId: string, button: HTMLElement) => {
    opener = button;
    after = null;
    setPending({ action, agentId });
    onSettled(() => {
      if (!dialog) return;
      dialog.showModal();
      // A tall confirmation opens at its title; its buttons stay in view at
      // the bottom, «Отмена» focused.
      dialog.scrollTop = 0;
    });
  };

  const focus = (selector: string) => {
    const target = section?.querySelector<HTMLElement>(selector);
    target?.focus();
    return Boolean(target);
  };

  return (
    <section
      class="team-section"
      aria-labelledby={titleId}
      ref={(element) => (section = element)}
    >
      <div class="team-section-head">
        <h3 id={titleId} tabindex="-1" data-view-title>
          {text.roster.title}
        </h3>
        <span class="count">{strings.number(agents().length)}</span>
        <button
          type="button"
          class="ov-button roster-add"
          data-opener="roster:add"
          onClick={() => props.onAddRole("roster:add")}
        >
          <PlusIcon />
          {text.roster.add}
        </button>
      </div>
      <div class="roster-table">
        <div class="roster-columns" aria-hidden="true">
          <span class="roster-column-name">{columns.agent}</span>
          <span>{columns.model}</span>
          <span>{columns.account}</span>
          <span>{columns.state}</span>
          <span>{columns.task}</span>
        </div>
        <ul class="roster" aria-label={text.roster.title}>
          <For each={agents()}>
            {(agent) => (
              <li
                class="roster-item"
                data-manage={canPause(agent) ? "" : undefined}
              >
                <AgentRow
                  session={props.session}
                  agent={agent}
                  opener={`roster:${agent.id}`}
                  onOpen={props.onOpenAgent}
                />
                <Show when={canPause(agent)}>
                  <RoleManage
                    agent={agent}
                    open={openRow() === agent.id}
                    onToggle={() =>
                      setOpenRow((current) =>
                        current === agent.id ? null : agent.id,
                      )
                    }
                    onAsk={(action, button) => ask(action, agent.id, button)}
                  />
                </Show>
              </li>
            )}
          </For>
        </ul>
      </div>
      <p class="agent-notice" role="status">
        {props.session.rosterNotice()}
      </p>
      <Show when={props.session.removed().length > 0}>
        <RemovedRoles
          roles={props.session.removed()}
          open={removedOpen()}
          onToggle={() => setRemovedOpen((open) => !open)}
          onOpen={props.onOpenAgent}
        />
      </Show>

      <dialog
        class="team-dialog"
        aria-labelledby={dialogTitleId}
        aria-describedby={dialogTextId}
        ref={(element) => (dialog = element)}
        onClose={() => {
          setPending(null);
          const target = after;
          const back = opener;
          after = null;
          opener = null;
          if (target) {
            onSettled(() => {
              if (!focus(target) && back?.isConnected) back.focus();
            });
          } else if (back?.isConnected) back.focus();
        }}
      >
        <Show when={pending()} keyed>
          {(current) => (
            <RoleConfirm
              session={props.session}
              pending={current}
              titleId={dialogTitleId}
              textId={dialogTextId}
              onCancel={() => dialog?.close()}
              onDone={(action, agentId) => {
                if (action === "remove") {
                  setOpenRow(null);
                  after = "[data-removed-toggle]";
                } else {
                  after = `[data-role-action="${action === "pause" ? "resume" : "pause"}:${CSS.escape(agentId)}"]`;
                }
                dialog?.close();
              }}
            />
          )}
        </Show>
      </dialog>
    </section>
  );
}
