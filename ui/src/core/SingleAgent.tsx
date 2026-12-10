// Single-agent mode (adapters.md 9, ADE-65): the project's one agent on its
// «Обзор», where a team project shows its team. Before the first start a
// short form asks for the agent CLI, the account and the model, each set to
// what the launch order picks (accounts.md 3.1), so with one account the
// owner presses one button. Then the role tab's header, its actions and its
// terminal. Plain terminals stay in the Worktree tab.
import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  lazy,
} from "solid-js";
import { StartOffer } from "../accounts/StartOffer";
import { createStarts } from "../accounts/StartAccounts";
import { ClientMark } from "../clients/ClientMark";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { strings } from "../strings";
import { ErrorMessage, Progress } from "./parts";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import { RoleTabHeader } from "./RoleTabHeader";

const TerminalView = lazy(async () => ({
  default: (await import("../terminal/view")).TerminalView,
}));
const text = strings.terminal.single;

/** Every agent CLI the account record knows. */
const offered: readonly Common_AccountClient[] = [
  "claude_code",
  "codex",
  "qwen_code",
  "antigravity",
];
const supported: readonly Common_AccountClient[] = ["claude_code", "codex"];

export function SingleAgent(props: {
  controls: ProjectTerminalActions;
  /** The overview is on screen: ask the core, attach the terminal. */
  open: boolean;
  /** Opens the Worktree tab, where the plain terminals are. */
  onTerminals: () => void;
}) {
  const heading = createUniqueId();
  const { action, client, roleTab } = props.controls;
  return (
    <section class="single-agent" aria-labelledby={heading}>
      <div class="single-agent-head">
        <h3 id={heading}>{text.title}</h3>
        <button type="button" class="quiet" onClick={props.onTerminals}>
          {text.terminals}
        </button>
      </div>
      <Show when={client()}>
        <Show
          when={props.controls.roleAvailable()}
          fallback={<p class="muted">{text.unavailable}</p>}
        >
          <Show
            when={roleTab()}
            fallback={<StartForm controls={props.controls} open={props.open} />}
          >
            {(current) => (
              <>
                <RoleTabHeader
                  terminal={current()}
                  controls={props.controls}
                  single
                />
                <AgentScreen controls={props.controls} open={props.open} />
              </>
            )}
          </Show>
        </Show>
      </Show>
      <Progress
        action={action}
        what={strings.terminal[props.controls.activity()]}
      />
      <Show when={action.error()}>
        {(error) => <ErrorMessage error={error()} />}
      </Show>
    </section>
  );
}

function StartForm(props: { controls: ProjectTerminalActions; open: boolean }) {
  const [client, setClient] = createSignal<Common_AccountClient>("claude_code");
  const ids = {
    client: createUniqueId(),
    account: createUniqueId(),
    model: createUniqueId(),
    reason: createUniqueId(),
  };
  const starts = createStarts(
    props.controls.accounts,
    props.controls.projectId,
    supported,
    () => props.open,
  );
  const resolved = () =>
    starts.starts()?.find((entry) => entry.client === client())?.start;
  const accounts = (selected: Common_AccountClient) =>
    (props.controls.accounts()?.list() ?? []).filter(
      (account) => account.client === selected,
    );
  const launchOrder = () => {
    const start = resolved();
    return start?.kind === "account"
      ? text.launchOrderAccount(start.label)
      : text.launchOrder;
  };
  /** What stops the default start before the core is asked. */
  const blocked = () => {
    const start = resolved();
    if (start?.kind === "notInstalled") return text.notInstalled;
    if (start?.kind === "none" && accounts(client()).length === 0)
      return text.noAccount;
    return undefined;
  };
  const busy = () => props.controls.busy();

  return (
    <>
      <form
        class="core-form single-agent-start"
        onSubmit={(event) => {
          event.preventDefault();
          const values = new FormData(event.currentTarget);
          const account = String(values.get("account") ?? "");
          const model = String(values.get("model") ?? "").trim();
          const selected = client();
          props.controls.mutateRole("agent.start", {
            project_id: props.controls.projectId(),
            role: {
              key: "agent",
              title:
                selected === "codex"
                  ? strings.accounts.clients.codex
                  : strings.terminal.role.title,
            },
            client: selected,
            cwd: { kind: "project" },
            ...(account ? { account_id: account } : {}),
            ...(model ? { model } : {}),
          });
        }}
      >
        <p class="muted">{text.lead}</p>
        <label for={ids.client}>{text.client}</label>
        <div class="client-select">
          <ClientMark client={client()} />
          <select
            id={ids.client}
            name="client"
            value={client()}
            disabled={busy()}
            onChange={(event) => {
              const selected = event.currentTarget.value;
              if (selected === "claude_code" || selected === "codex")
                setClient(selected);
            }}
          >
            <For each={offered}>
              {(client) => (
                <option value={client} disabled={!supported.includes(client)}>
                  {supported.includes(client)
                    ? strings.accounts.clients[client]
                    : text.noAdapter(strings.accounts.clients[client])}
                </option>
              )}
            </For>
          </select>
        </div>
        <Show when={client()} keyed>
          {(selected) => (
            <>
              <label for={ids.account}>{text.account}</label>
              <select id={ids.account} name="account" disabled={busy()}>
                <option value="">{launchOrder()}</option>
                <For each={accounts(selected)}>
                  {(account) => (
                    <option value={account.id}>{account.label}</option>
                  )}
                </For>
              </select>
              <label for={ids.model}>{text.model}</label>
              <input
                id={ids.model}
                name="model"
                maxlength={200}
                autocomplete="off"
                placeholder={text.modelDefault}
                disabled={busy()}
              />
            </>
          )}
        </Show>
        <div class="core-form-actions">
          <button
            type="submit"
            class="primary"
            disabled={busy() || Boolean(blocked())}
            aria-describedby={blocked() ? ids.reason : undefined}
          >
            <ClientMark client={client()} />
            {client() === "codex"
              ? strings.shell.palette.actions.launchCodex
              : text.start}
          </button>
        </div>
        <Show when={blocked()}>
          {(reason) => (
            <p id={ids.reason} class="muted">
              {reason()}
            </p>
          )}
        </Show>
      </form>
      <Show when={blocked() === text.noAccount}>
        <StartOffer client={client()} />
      </Show>
    </>
  );
}

/** The role tab's terminal while the overview is on screen. */
function AgentScreen(props: {
  controls: ProjectTerminalActions;
  open: boolean;
}) {
  const view = createMemo(
    () => {
      const current = props.controls.roleTab();
      return current
        ? {
            id: current.id,
            generation: current.generation,
            ended: current.state === "exited" || current.state === "lost",
          }
        : null;
    },
    {
      equals: (previous, next) =>
        previous?.id === next?.id &&
        previous?.generation === next?.generation &&
        previous?.ended === next?.ended,
    },
  );
  return (
    <Show when={props.open && props.controls.client()} keyed>
      {(connected) => (
        <Show when={view()}>
          {(current) => (
            <TerminalView
              client={connected}
              terminalId={current().id}
              generation={current().generation}
              label={text.screen}
              ended={current().ended}
            />
          )}
        </Show>
      )}
    </Show>
  );
}
