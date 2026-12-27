// An agent's live view: who it is and what it does, the controls (stop or
// start, restart, replace, model, account) and two tabs, its terminal and its
// dialogue. Stop, restart and replace ask first; model and account are chosen
// in the same dialog. In the concept nothing runs.
import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { ClientName } from "../clients/ClientMark";
import { modelIdAttributes } from "../clients/model-name";
import { teamClientIcon } from "../clients/marks";
import { ModelPicker, demoModelOptions } from "../clients/ModelPicker";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import {
  ChatIcon,
  KeyIcon,
  PlayIcon,
  RestartIcon,
  SparkIcon,
  StopIcon,
  SwapIcon,
  TerminalIcon,
} from "./icons";
import { AgentMark, AgentState, RichText, TeamBack } from "./parts";
import { clientModel, isExhausted, type TeamSession } from "./session";
import { TerminalReplay } from "./TerminalReplay";
import type { Agent, ClientId } from "./team-source";

const text = strings.team;
const confirm = text.confirm;

type Action = "stop" | "restart" | "replace" | "model" | "account";
type Tab = "terminal" | "dialogue";
const tabs: readonly Tab[] = ["terminal", "dialogue"];

interface Choice {
  value: string;
  label: string;
  detail: string | null;
  /** Why this choice will not work now: a spent account. */
  warning: string | null;
  exhausted: boolean;
  current: boolean;
}

/** The control a state points the owner to. */
function suggested(agent: Agent): Action | "start" | null {
  if (agent.state === "stuck") return "restart";
  if (agent.state === "no_account" || agent.state === "limit") return "account";
  if (agent.state === "stopped") return "start";
  return null;
}

function hint(agent: Agent, removedAt: string | null): string | null {
  if (removedAt) return text.agent.hint.removed(removedAt);
  switch (agent.state) {
    case "stuck":
      return text.agent.hint.stuck(agent.stateMinutes ?? 0);
    case "limit":
      return text.agent.hint.limit(
        agent.account ?? text.noAccount,
        agent.limitReset,
      );
    case "no_account":
      return text.agent.hint.no_account;
    case "stopped":
      return text.agent.hint.stopped;
    case "starting":
      return text.agent.hint.starting;
    case "paused":
      return text.agent.hint.paused(agent.pausedAt ?? text.now());
    default:
      return null;
  }
}

/** A control button; one element for its whole life, so focus stays on it. */
function Control(props: {
  action: Action | "start";
  suggested: boolean;
  /** Gets the button itself: WebKit does not focus a button on click. */
  onClick: (button: HTMLButtonElement) => void;
  children: JSX.Element;
}) {
  let button: HTMLButtonElement | undefined;
  return (
    <button
      type="button"
      class="agent-control"
      data-control={props.action}
      data-suggested={props.suggested ? "" : undefined}
      ref={(element) => (button = element)}
      onClick={() => {
        if (button) props.onClick(button);
      }}
    >
      {props.children}
    </button>
  );
}

function Dialogue(props: {
  session: TeamSession;
  agent: Agent;
  /** A removed role's dialogue is history: no new messages. */
  readOnly: boolean;
}) {
  const fieldId = createUniqueId();
  let field: HTMLTextAreaElement | undefined;
  const send = () => {
    if (!field) return;
    props.session.send(props.agent.id, field.value);
    field.value = "";
  };
  return (
    <div class="dialogue">
      <Show
        when={props.agent.dialogue.length > 0}
        fallback={<p class="muted">{text.agent.dialogueEmpty}</p>}
      >
        <ol class="thread" aria-label={text.agent.dialogue}>
          <For each={props.agent.dialogue}>
            {(entry) => (
              <li
                class="message"
                data-owner={entry.from === "owner" ? "" : undefined}
              >
                <p class="message-head">
                  <span class="message-from">
                    {props.session.partyName(entry.from)}
                  </span>
                  <span class="muted">
                    {" → "}
                    {props.session.partyName(entry.to)}
                  </span>
                  <time class="message-time">{entry.at}</time>
                </p>
                <p class="message-text">
                  <RichText text={entry.text} />
                </p>
              </li>
            )}
          </For>
        </ol>
      </Show>
      <form
        class="composer"
        hidden={props.readOnly}
        onSubmit={(event) => {
          event.preventDefault();
          send();
        }}
      >
        <label for={fieldId} class="composer-label">
          {text.agent.composer(props.agent.name)}
        </label>
        <div class="composer-row">
          <textarea
            id={fieldId}
            rows="2"
            ref={(element) => (field = element)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
                event.preventDefault();
                send();
              }
            }}
          />
          <button type="submit">{text.agent.send}</button>
        </div>
      </form>
    </div>
  );
}

function AgentPanel(props: {
  session: TeamSession;
  agent: Agent;
  backLabel: string;
  onBack: () => void;
  onOpenTask: (taskId: string, opener: string) => void;
}) {
  const titleId = createUniqueId();
  const dialogTitleId = createUniqueId();
  const dialogTextId = createUniqueId();
  const [tab, setTab] = createSignal<Tab>("terminal");
  const [pending, setPending] = createSignal<Action | null>(null);
  const clientId = createUniqueId();
  const [pickedClient, setPickedClient] = createSignal(props.agent.client);
  const [model, setModel] = createSignal("");
  const [effort, setEffort] = createSignal("");
  const modelOptions = () =>
    demoModelOptions(pickedClient(), props.session.team.models[pickedClient()]);
  const pickedModel = () => model().trim() || modelOptions().default_model;
  const clients = Object.keys(text.clients) as ClientId[];
  const tabRefs: Partial<Record<Tab, HTMLButtonElement>> = {};
  const tabIds = { terminal: createUniqueId(), dialogue: createUniqueId() };
  const panelIds = { terminal: createUniqueId(), dialogue: createUniqueId() };
  let dialog: HTMLDialogElement | undefined;
  let opener: HTMLElement | null = null;

  const task = () => props.session.task(props.agent.taskId);
  const advice = () => suggested(props.agent);
  const stopped = () => props.agent.state === "stopped";
  const removedAt = () =>
    props.session.removed().find((entry) => entry.agent.id === props.agent.id)
      ?.removedAt ?? null;
  /** A paused or removed role is run from its row, not from here. */
  const managed = () => removedAt() === null && props.agent.state !== "paused";

  const choices = createMemo((): Choice[] => {
    const agent = props.agent;
    const team = props.session.team;
    switch (pending()) {
      case "account":
        return team.accounts
          .filter((account) => account.client === agent.client)
          .map((account) => ({
            value: account.name,
            label: account.name,
            detail: confirm.account.usage(account.fiveHour, account.week),
            exhausted: isExhausted(account),
            warning:
              isExhausted(account) && account.reset
                ? confirm.account.exhausted(account.reset)
                : null,
            current: account.name === agent.account,
          }));
      default:
        return [];
    }
  });
  /** The choice offered first: not the current one, and one that works. */
  const firstChoice = () => {
    const open = choices().filter((choice) => !choice.current);
    return (open.find((choice) => !choice.exhausted) ?? open[0])?.value ?? null;
  };

  const ask = (action: Action, button: HTMLButtonElement) => {
    opener = button;
    if (action === "replace") {
      setPickedClient(
        clients.find(
          (client) =>
            client !== props.agent.client &&
            props.session.team.models[client].length > 0,
        ) ?? props.agent.client,
      );
      setModel("");
      setEffort("");
    } else if (action === "model") {
      setPickedClient(props.agent.client);
      setModel(props.agent.model);
      setEffort(props.agent.effort ?? "");
    }
    setPending(action);
    onSettled(() => dialog?.showModal());
  };

  const apply = (action: Action, choice: string | null) => {
    const id = props.agent.id;
    switch (action) {
      case "stop":
        props.session.toggleRun(id);
        return;
      case "restart":
        props.session.restart(id);
        return;
      case "replace": {
        const model = pickedModel();
        if (model) props.session.replace(id, pickedClient(), model, effort());
        return;
      }
      case "model": {
        const model = pickedModel();
        if (model) props.session.setModel(id, model, effort());
        return;
      }
      case "account":
        if (choice) props.session.setAccount(id, choice);
        return;
    }
  };

  const selectTab = (next: Tab, focus: boolean) => {
    setTab(next);
    if (focus) tabRefs[next]?.focus();
  };

  const onTabKey = (event: KeyboardEvent) => {
    const index = tabs.indexOf(tab());
    const next =
      event.key === "ArrowRight"
        ? tabs[(index + 1) % tabs.length]
        : event.key === "ArrowLeft"
          ? tabs[(index - 1 + tabs.length) % tabs.length]
          : event.key === "Home"
            ? tabs[0]
            : event.key === "End"
              ? tabs[tabs.length - 1]
              : undefined;
    if (!next) return;
    event.preventDefault();
    selectTab(next, true);
  };

  const dialogTitle = (action: Action) => {
    const name = props.agent.name;
    switch (action) {
      case "stop":
        return confirm.stop.title(name);
      case "restart":
        return confirm.restart.title(name);
      case "replace":
        return confirm.replace.title(name);
      case "model":
        return confirm.model.title(name);
      case "account":
        return confirm.account.title(name);
    }
  };

  const dialogText = (action: Action) => {
    const current = task();
    const label = current ? `${current.id} «${current.title}»` : null;
    switch (action) {
      case "stop":
        return confirm.stop.text(label);
      case "restart":
        return confirm.restart.text;
      case "replace":
        return confirm.replace.text(label);
      case "model":
        return confirm.model.text;
      case "account":
        return choices().length > 0
          ? confirm.account.text
          : confirm.account.none;
    }
  };

  const confirmLabel = (action: Action) =>
    action === "stop"
      ? confirm.stop.confirm
      : action === "restart"
        ? confirm.restart.confirm
        : action === "replace"
          ? confirm.replace.confirm
          : action === "model"
            ? confirm.model.confirm
            : confirm.account.confirm;

  return (
    <div class="team-view agent-view" role="group" aria-labelledby={titleId}>
      <TeamBack label={props.backLabel} onBack={props.onBack} />
      <header class="team-view-head agent-head">
        <AgentMark agent={props.agent} large />
        <div class="agent-head-text">
          <h3 id={titleId} tabindex="-1" data-view-title>
            {props.agent.name}
          </h3>
          <p class="agent-head-state">
            <span class="muted">{text.roles[props.agent.role]}</span>
            <AgentState agent={props.agent} />
          </p>
        </div>
        <dl class="team-facts agent-facts">
          <div>
            <dt>{text.agent.model}</dt>
            <dd {...modelIdAttributes(props.agent.model)}>
              <ClientName client={teamClientIcon[props.agent.client]}>
                {clientModel(props.agent)}
              </ClientName>
            </dd>
          </div>
          <div>
            <dt>{text.agent.account}</dt>
            <dd
              translate="no"
              data-missing={props.agent.account === null ? "" : undefined}
            >
              {props.agent.account ?? text.noAccount}
            </dd>
          </div>
          <div>
            <dt>{text.agent.task}</dt>
            <dd>
              <Show when={task()} fallback={props.agent.activity}>
                {(current) => (
                  <button
                    type="button"
                    class="team-link"
                    data-opener={`task:${current().id}`}
                    onClick={() =>
                      props.onOpenTask(current().id, `task:${current().id}`)
                    }
                  >
                    <span class="task-id" translate="no">
                      {current().id}
                    </span>{" "}
                    {current().title}
                  </button>
                )}
              </Show>
            </dd>
          </div>
        </dl>
      </header>

      <Show when={hint(props.agent, removedAt())}>
        {(message) => (
          <p class="agent-hint" data-state={props.agent.state}>
            {message()}
          </p>
        )}
      </Show>

      <div
        class="agent-controls"
        role="group"
        aria-label={text.agent.controls}
        hidden={!managed()}
      >
        <Control
          action={stopped() ? "start" : "stop"}
          suggested={advice() === "start"}
          onClick={(button) =>
            stopped()
              ? props.session.toggleRun(props.agent.id)
              : ask("stop", button)
          }
        >
          <Show when={stopped()} fallback={<StopIcon />}>
            <PlayIcon />
          </Show>
          {stopped() ? text.agent.start : text.agent.stop}
        </Control>
        <Control
          action="restart"
          suggested={advice() === "restart"}
          onClick={(button) => ask("restart", button)}
        >
          <RestartIcon />
          {text.agent.restart}
        </Control>
        <Control
          action="replace"
          suggested={false}
          onClick={(button) => ask("replace", button)}
        >
          <SwapIcon />
          {text.agent.replace}
        </Control>
        <Control
          action="model"
          suggested={false}
          onClick={(button) => ask("model", button)}
        >
          <SparkIcon />
          {text.agent.changeModel}
        </Control>
        <Control
          action="account"
          suggested={advice() === "account"}
          onClick={(button) => ask("account", button)}
        >
          <KeyIcon />
          {props.agent.account === null
            ? text.agent.chooseAccount
            : text.agent.changeAccount}
        </Control>
      </div>
      <p class="agent-notice" role="status">
        {props.session.notice(props.agent.id) ?? ""}
      </p>

      <div
        class="agent-tabs"
        role="tablist"
        aria-label={text.agent.views}
        onKeyDown={onTabKey}
      >
        <For each={tabs}>
          {(name) => (
            <button
              type="button"
              role="tab"
              id={tabIds[name]}
              class="agent-tab"
              aria-selected={tab() === name ? "true" : "false"}
              aria-controls={panelIds[name]}
              tabindex={tab() === name ? 0 : -1}
              ref={(element) => (tabRefs[name] = element)}
              onClick={() => selectTab(name, false)}
            >
              {name === "terminal" ? <TerminalIcon /> : <ChatIcon />}
              {name === "terminal" ? text.agent.terminal : text.agent.dialogue}
            </button>
          )}
        </For>
      </div>
      <div
        role="tabpanel"
        id={panelIds.terminal}
        aria-labelledby={tabIds.terminal}
        class="agent-panel"
        hidden={tab() !== "terminal"}
      >
        <TerminalReplay agent={props.agent} seen={props.session.seen} />
      </div>
      <div
        role="tabpanel"
        id={panelIds.dialogue}
        aria-labelledby={tabIds.dialogue}
        class="agent-panel"
        hidden={tab() !== "dialogue"}
      >
        <Dialogue
          session={props.session}
          agent={props.agent}
          readOnly={removedAt() !== null}
        />
      </div>

      <dialog
        class="team-dialog"
        aria-labelledby={dialogTitleId}
        aria-describedby={dialogTextId}
        ref={(element) => (dialog = element)}
        onClose={() => {
          setPending(null);
          if (opener?.isConnected) opener.focus();
          opener = null;
        }}
      >
        <Show when={pending()}>
          {(action) => (
            <form
              class="team-dialog-body"
              onSubmit={(event) => {
                event.preventDefault();
                const data = new FormData(event.currentTarget);
                const choice = data.get("choice");
                apply(action(), typeof choice === "string" ? choice : null);
                dialog?.close();
              }}
            >
              <h4 id={dialogTitleId}>{dialogTitle(action())}</h4>
              <p id={dialogTextId}>{dialogText(action())}</p>
              <Show when={action() === "replace" || action() === "model"}>
                <div class="single-agent-fields">
                  <Show when={action() === "replace"}>
                    <div class="single-agent-field">
                      <label for={clientId}>
                        {strings.terminal.single.client}
                      </label>
                      <Dropdown
                        id={clientId}
                        label={strings.terminal.single.client}
                        value={pickedClient()}
                        options={clients.map((client) => ({
                          value: client,
                          label: text.clients[client],
                        }))}
                        onChange={(client) => {
                          setPickedClient(client);
                          setModel("");
                          setEffort("");
                        }}
                      />
                    </div>
                  </Show>
                  <Show when={pickedClient()} keyed>
                    {(client) => (
                      <ModelPicker
                        options={demoModelOptions(
                          client,
                          props.session.team.models[client],
                        )}
                        model={model()}
                        effort={effort()}
                        onModel={setModel}
                        onEffort={setEffort}
                      />
                    )}
                  </Show>
                </div>
              </Show>
              <Show when={action() === "account" && choices().length > 0}>
                <fieldset class="choices">
                  <legend>{confirm.account.choice}</legend>
                  <For each={choices()}>
                    {(choice) => (
                      <label class="choice">
                        <input
                          type="radio"
                          name="choice"
                          value={choice.value}
                          checked={choice.value === firstChoice()}
                          disabled={choice.current}
                          autofocus={choice.value === firstChoice()}
                        />
                        <span class="choice-text">
                          <span class="choice-label" translate="no">
                            {choice.label}
                          </span>{" "}
                          <Show when={choice.detail}>
                            {(detail) => (
                              <span
                                class={[
                                  "choice-detail",
                                  {
                                    "choice-warning":
                                      choice.exhausted && !choice.warning,
                                  },
                                ]}
                              >
                                {detail()}
                              </span>
                            )}
                          </Show>{" "}
                          <Show when={choice.warning}>
                            {(warning) => (
                              <span class="choice-warning">{warning()}</span>
                            )}
                          </Show>
                        </span>
                      </label>
                    )}
                  </For>
                </fieldset>
              </Show>
              <p class="team-dialog-note">{confirm.note}</p>
              <div class="team-dialog-actions">
                <button
                  type="button"
                  autofocus={action() === "stop" || action() === "restart"}
                  onClick={() => dialog?.close()}
                >
                  {confirm.cancel}
                </button>
                <Show
                  when={
                    action() === "stop" ||
                    action() === "restart" ||
                    firstChoice() !== null ||
                    ((action() === "model" || action() === "replace") &&
                      pickedModel() !== null)
                  }
                >
                  <button
                    type="submit"
                    class="team-confirm"
                    data-danger={action() === "stop" ? "" : undefined}
                  >
                    {confirmLabel(action())}
                  </button>
                </Show>
              </div>
            </form>
          )}
        </Show>
      </dialog>
    </div>
  );
}

export function AgentView(props: {
  session: TeamSession;
  agentId: string;
  backLabel: string;
  onBack: () => void;
  onOpenTask: (taskId: string, opener: string) => void;
}) {
  return (
    <Show
      when={props.session.agent(props.agentId)}
      fallback={
        <div class="team-view">
          <TeamBack label={props.backLabel} onBack={props.onBack} />
          <p class="muted" tabindex="-1" data-view-title>
            {text.missing}
          </p>
        </div>
      }
    >
      {(agent) => (
        <AgentPanel
          session={props.session}
          agent={agent()}
          backLabel={props.backLabel}
          onBack={props.onBack}
          onOpenTask={props.onOpenTask}
        />
      )}
    </Show>
  );
}
