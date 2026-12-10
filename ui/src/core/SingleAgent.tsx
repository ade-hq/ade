// Single-agent mode (adapters.md 9, ADE-65): the project's one agent on its
// «Обзор», where a team project shows its team. Before the first start a
// short form asks for the agent CLI, the account and the model, each set to
// what the launch order picks (accounts.md 3.1), so with one account the
// owner presses one button. Then, as v3-single (ADE-73): the agent's card
// beside what waits for you, the agent's terminal under them, and the
// agent's limits beside CI. Plain terminals are on «Терминалы».
import {
  For,
  Loading,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  lazy,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { NoAccount } from "../accounts/NoAccount";
import { createStarts } from "../accounts/StartAccounts";
import { ClientMark } from "../clients/ClientMark";
import type {
  Common_AccountClient,
  Common_AccountLimitWindow,
  Common_Terminal,
} from "../ipc/wire.generated";
import { Bar, Card, noValue, usageTone } from "../overview/parts";
import { Dropdown } from "../shell/Dropdown";
import { ArrowRight } from "../shell/icons";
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
  /** The overview's blocks, between the agent's card and its terminal. */
  children?: JSX.Element;
}) {
  const heading = createUniqueId();
  const { action, client, roleTab } = props.controls;
  let screen: HTMLDivElement | undefined;
  /** «Диалог» and «Ждёт вас»: to the agent's terminal, ready to type. */
  const toDialog = () => {
    screen?.scrollIntoView({ block: "nearest" });
    screen?.querySelector<HTMLElement>("textarea")?.focus();
  };
  return (
    <section class="single-agent" aria-labelledby={heading}>
      <h3 id={heading} class="visually-hidden">
        {text.title}
      </h3>
      <div class="single-agent-top">
        <div class="single-agent-card">
          <Show when={client()}>
            <Show
              when={props.controls.roleAvailable()}
              fallback={<p class="muted">{text.unavailable}</p>}
            >
              <Show
                when={roleTab()}
                fallback={
                  <StartForm
                    controls={props.controls}
                    open={props.open}
                    onTerminals={props.onTerminals}
                  />
                }
              >
                {(current) => (
                  <RoleTabHeader
                    terminal={current()}
                    controls={props.controls}
                    single
                    onDialog={toDialog}
                  />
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
        </div>
        <AgentWaiting terminal={roleTab()} onOpen={toDialog} />
      </div>
      {props.children}
      <Show when={roleTab()}>
        <div class="single-agent-screen" ref={(element) => (screen = element)}>
          <AgentScreen controls={props.controls} open={props.open} />
        </div>
      </Show>
    </section>
  );
}

/** What the agent waits for from the owner: an answer, an approval, room. */
type Waiting = "waiting_input" | "waiting_approval" | "at_limit";

function waitingFor(terminal: Common_Terminal | undefined): Waiting | null {
  const state = terminal?.agent?.state;
  if (terminal?.state !== "running") return null;
  return state === "waiting_input" ||
    state === "waiting_approval" ||
    state === "at_limit"
    ? state
    : null;
}

/** «Ждёт вас» for the one agent: what it waits for and since when. */
function AgentWaiting(props: {
  terminal: Common_Terminal | undefined;
  onOpen: () => void;
}) {
  const waiting = () => waitingFor(props.terminal);
  const minutes = () => {
    const since = props.terminal?.agent?.state_since;
    return since
      ? Math.max(0, Math.floor((Date.now() - Date.parse(since)) / 60_000))
      : 0;
  };
  return (
    <Card
      area="agent-waiting"
      title={strings.overview.waiting.title}
      count={waiting() ? 1 : undefined}
    >
      <Show
        when={waiting()}
        fallback={<p class="muted">{strings.overview.waiting.empty}</p>}
      >
        {(kind) => (
          <ul class="ov-rows">
            <li>
              <button
                type="button"
                class="ov-row ov-waiting-row"
                onClick={() => props.onOpen()}
              >
                <ArrowRight />
                <span class="ov-row-main">{text.waiting[kind()]}</span>
                <span class="ov-row-meta">
                  {strings.overview.ago(minutes())}
                </span>
              </button>
            </li>
          </ul>
        )}
      </Show>
    </Card>
  );
}

/** A limit window by its length: «5 ч», «неделя», «месяц», else its name. */
function windowName(window: Common_AccountLimitWindow): string {
  const periods = strings.overview.limits.periods;
  if (window.window_minutes === 300) return periods.fiveHour;
  if (window.window_minutes === 7 * 24 * 60) return periods.week;
  if (
    window.window_minutes !== null &&
    window.window_minutes >= 28 * 24 * 60 &&
    window.window_minutes <= 31 * 24 * 60
  )
    return periods.month;
  return window.name;
}

/** «Лимиты агента»: the windows of the account the agent runs on. */
export function AgentLimits(props: { controls: ProjectTerminalActions }) {
  const account = () => {
    const id = props.controls.roleTab()?.accounts?.[0]?.account_id;
    return id
      ? props.controls
          .accounts()
          ?.list()
          .find((entry) => entry.id === id)
      : undefined;
  };
  return (
    <Card area="limits" title={text.limits}>
      <Show
        when={account()}
        fallback={
          <p class="muted" title={text.limitsPending}>
            {noValue}
          </p>
        }
      >
        {(current) => (
          <div class="ov-agent-limits">
            <span class="ov-limit-name" translate="no" title={current().label}>
              {current().label}
            </span>
            <Show
              when={(current().limits?.windows.length ?? 0) > 0}
              fallback={<span class="muted">{noValue}</span>}
            >
              <ul class="ov-agent-windows">
                <For each={current().limits?.windows ?? []}>
                  {(window) => (
                    <li class="ov-agent-window">
                      <span class="ov-agent-window-head">
                        <span>{windowName(window)}</span>
                        <span>
                          {window.used_percent === null
                            ? noValue
                            : strings.overview.percent(window.used_percent)}
                        </span>
                      </span>
                      <Bar
                        value={window.used_percent ?? 0}
                        tone={usageTone(window.used_percent ?? 0)}
                      />
                      <Show when={window.resets_at}>
                        {(at) => (
                          <span class="muted">
                            {strings.overview.limits.reset(
                              strings.overview.when(at()),
                            )}
                          </span>
                        )}
                      </Show>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </div>
        )}
      </Show>
    </Card>
  );
}

/**
 * The one «Запустить» of an agent: on the single agent's card, and at the top
 * of «Агенты» in a team (ADE-73): the client, its account, the model and the
 * folder the agent works in.
 */
export function StartForm(props: {
  controls: ProjectTerminalActions;
  open: boolean;
  onTerminals: () => void;
  /** After the start is sent, as a team moves to «Терминалы». */
  onStarted?: () => void;
}) {
  const [client, setClient] = createSignal<Common_AccountClient>("claude_code");
  const [folder, setFolder] = createSignal("");
  const ids = {
    title: createUniqueId(),
    lead: createUniqueId(),
    client: createUniqueId(),
    account: createUniqueId(),
    model: createUniqueId(),
    folder: createUniqueId(),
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
        aria-labelledby={ids.title}
        aria-describedby={ids.lead}
        onSubmit={(event) => {
          event.preventDefault();
          const values = new FormData(event.currentTarget);
          const account = String(values.get("account") ?? "");
          const model = String(values.get("model") ?? "").trim();
          const folder = String(values.get("folder") ?? "");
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
            cwd: folder
              ? { kind: "worktree", worktree_id: folder }
              : { kind: "project" },
            ...(account ? { account_id: account } : {}),
            ...(model ? { model } : {}),
          });
          props.onStarted?.();
        }}
      >
        <div class="single-agent-start-head">
          <h5 id={ids.title}>{strings.terminal.role.title}</h5>
          <button type="button" class="quiet" onClick={props.onTerminals}>
            {text.terminals}
          </button>
        </div>
        <p id={ids.lead} class="visually-hidden">
          {text.lead}
        </p>
        <div class="single-agent-fields">
          <div class="single-agent-field">
            <label for={ids.client}>{text.client}</label>
            <div class="client-select">
              <Dropdown
                id={ids.client}
                label={text.client}
                name="client"
                value={client()}
                disabled={busy()}
                options={offered.map((each) => ({
                  value: each,
                  label: strings.accounts.clients[each],
                  disabled: !supported.includes(each),
                  hint: supported.includes(each)
                    ? undefined
                    : text.noAdapter(strings.accounts.clients[each]),
                  icon: () => <ClientMark client={each} />,
                }))}
                onChange={(selected) => {
                  if (supported.includes(selected)) setClient(selected);
                }}
              />
            </div>
          </div>
          <Show when={client()} keyed>
            {(selected) => {
              const [account, setAccount] = createSignal("");
              return (
                <>
                  <div class="single-agent-field">
                    <label for={ids.account}>{text.account}</label>
                    <Dropdown
                      id={ids.account}
                      class="start-account"
                      label={text.account}
                      name="account"
                      value={account()}
                      disabled={busy()}
                      options={[
                        { value: "", label: launchOrder() },
                        ...accounts(selected).map((entry) => ({
                          value: entry.id,
                          label: entry.label,
                        })),
                      ]}
                      onChange={setAccount}
                    />
                  </div>
                  <div class="single-agent-field">
                    <label for={ids.model}>{text.model}</label>
                    <input
                      id={ids.model}
                      name="model"
                      maxlength={200}
                      autocomplete="off"
                      placeholder={text.modelDefault}
                      disabled={busy()}
                    />
                  </div>
                </>
              );
            }}
          </Show>
          {/* The worktrees arrive on their own; the field waits for them
              alone. */}
          <Loading fallback={null}>
            <div class="single-agent-field">
              <label for={ids.folder}>{strings.terminal.checkout}</label>
              <Dropdown
                id={ids.folder}
                label={strings.terminal.checkout}
                name="folder"
                value={folder()}
                disabled={busy()}
                options={[
                  { value: "", label: strings.terminal.mainCheckout },
                  ...props.controls.worktrees().map((worktree) => ({
                    value: worktree.id,
                    label: worktree.path,
                  })),
                ]}
                onChange={setFolder}
              />
            </div>
          </Loading>
        </div>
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
            <Show
              when={reason() === text.noAccount}
              fallback={
                <p id={ids.reason} class="muted">
                  {reason()}
                </p>
              }
            >
              <NoAccount client={client()} id={ids.reason} />
            </Show>
          )}
        </Show>
      </form>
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
