// Single-agent mode (adapters.md 9, ADE-65): the project's one agent on its
// «Обзор», where a team project shows its team. Before the first start a
// short form asks for the agent CLI, the account and the model, each set to
// what the launch order picks (accounts.md 3.1), so with one account the
// owner presses one button. Then, as v3-single (ADE-73): the agent's card
// beside what waits for you, and the agent's limits beside CI. The agent's
// terminal, as every other, is on «Терминалы»; «Диалог» opens its tab there with
// the dialogue in view (ADE-83).
import {
  For,
  Loading,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { NoAccount } from "../accounts/NoAccount";
import { createStarts } from "../accounts/StartAccounts";
import { ModelPicker, createModelOptions } from "../clients/ModelPicker";
import { ClientMark, ClientName } from "../clients/ClientMark";
import type {
  Common_AccountClient,
  Common_AccountLimitWindow,
  Common_ControlApproval,
  Common_Terminal,
} from "../ipc/wire.generated";
import type { ControlActions } from "../data/projects-source";
import { LimitRing } from "../overview/LimitRing";
import { Card, noValue } from "../overview/parts";
import { Dropdown } from "../shell/Dropdown";
import { ArrowRight, PlayIcon } from "../shell/icons";
import { strings } from "../strings";
import { pendingApprovals } from "./approvals";
import {
  ApprovalRows,
  KeptConsents,
  keptConsents,
  useControlActions,
} from "./ApprovalRows";
import { ErrorMessage, Progress } from "./parts";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import { ManagedLaunchNotice, RoleTabHeader } from "./RoleTabHeader";

const text = strings.terminal.single;

/** Every agent CLI the account record knows. */
const offered: readonly Common_AccountClient[] = [
  "claude_code",
  "codex",
  "qwen_code",
  "antigravity",
];
const supported: readonly Common_AccountClient[] = [
  "claude_code",
  "codex",
  "qwen_code",
  "antigravity",
];

export function SingleAgent(props: {
  controls: ProjectTerminalActions;
  /** The overview is on screen: ask the core. */
  open: boolean;
  /** Opens «Терминалы», where the terminals are. */
  onTerminals: () => void;
  /** The overview's blocks, under the agent's card. */
  children?: JSX.Element;
}) {
  const heading = createUniqueId();
  const { action, client, roleTab } = props.controls;
  /** «Диалог» and «Ждёт вас»: the agent's own tab on «Терминалы», dialogue in view. */
  const toDialog = () => {
    const current = roleTab();
    if (current) props.controls.setChosen(current.id);
    props.controls.setRoleView("dialogue");
    props.onTerminals();
  };
  /** control.md 6.4: «Открыть вкладку», the agent's screen on «Терминалы». */
  const toScreen = () => {
    const current = roleTab();
    if (current) props.controls.setChosen(current.id);
    props.controls.setRoleView("terminal");
    props.onTerminals();
  };
  const waiting = () => waitingFor(roleTab());
  // control.md section 10: the approvals agents need wait here too.
  const control = useControlActions();
  const approvals = createMemo(() => {
    const actions = control();
    return actions
      ? pendingApprovals(actions.approvals(), props.controls.projectId())
      : [];
  });
  const anyWaiting = () =>
    waiting() !== null ||
    approvals().length > 0 ||
    keptConsents(props.controls.projectId()).length > 0;
  let top: HTMLDivElement | undefined;
  return (
    <section class="single-agent" aria-labelledby={heading}>
      <h3 id={heading} class="visually-hidden">
        {text.title}
      </h3>
      {/* ADE-73: with nothing waiting, «Ждёт вас» is one quiet line and the
          agent's card takes the row. */}
      <div
        class="single-agent-top"
        data-waiting={anyWaiting() ? "" : undefined}
        ref={(element) => (top = element)}
      >
        <div class="single-agent-card">
          <Show when={client()}>
            <Show
              when={props.controls.roleAvailable()}
              fallback={<p class="muted">{text.unavailable}</p>}
            >
              <Show
                when={roleTab()}
                fallback={
                  <AgentIdle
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
                    onScreen={toScreen}
                  />
                )}
              </Show>
            </Show>
          </Show>
          <ManagedLaunchNotice controls={props.controls} />
          <Show when={!props.controls.managedPreparing()}>
            <Progress
              action={action}
              what={strings.terminal[props.controls.activity()]}
            />
          </Show>
          <Show when={props.controls.operationError()}>
            {(error) => <ErrorMessage error={error()} />}
          </Show>
          <Show when={!anyWaiting()}>
            {/* Where focus goes once the last approval leaves «Ждёт вас». */}
            <p class="single-agent-waiting-none" tabindex="-1">
              {text.waitingNone}
            </p>
          </Show>
        </div>
        <Show when={anyWaiting()}>
          <AgentWaiting
            kind={waiting()}
            terminal={roleTab()}
            onOpen={toDialog}
            approvals={approvals()}
            actions={control()}
            projectId={props.controls.projectId()}
            afterLast={() => () =>
              top?.querySelector<HTMLElement>(".single-agent-waiting-none")
            }
          />
        </Show>
      </div>
      {props.children}
    </section>
  );
}

/**
 * ADE-73 (v3-single): the agent before its start is one row, its client, the
 * model and its state; «Запустить» opens the form under it.
 */
function AgentIdle(props: {
  controls: ProjectTerminalActions;
  open: boolean;
  onTerminals: () => void;
}) {
  const formId = createUniqueId();
  const [shown, setShown] = createSignal(false);
  const [chosen, setChosen] = createSignal<Common_AccountClient>("claude_code");
  let box: HTMLDivElement | undefined;
  return (
    <div class="single-agent-idle" ref={(element) => (box = element)}>
      <div class="single-agent-row">
        <span class="role-tab-tile" aria-hidden="true">
          <ClientMark client={chosen()} />
        </span>
        <div class="single-agent-row-who">
          <span class="single-agent-row-client">
            <ClientName client={chosen()}>
              {strings.accounts.clients[chosen()]}
            </ClientName>
            <span class="muted"> · {text.modelDefault}</span>
          </span>
          <span class="single-agent-idle-state">{text.idle}</span>
        </div>
        <button
          type="button"
          class={
            shown() ? "quiet single-agent-open" : "primary single-agent-open"
          }
          aria-expanded={shown() ? "true" : "false"}
          aria-controls={formId}
          onClick={() => {
            const opening = !shown();
            setShown(opening);
            // The form takes the focus on its own start button.
            if (opening)
              onSettled(() =>
                box
                  ?.querySelector<HTMLElement>(
                    '.single-agent-start button[type="submit"]',
                  )
                  ?.focus(),
              );
          }}
        >
          <PlayIcon />
          {text.open}
        </button>
      </div>
      <StartForm
        controls={props.controls}
        open={props.open}
        onTerminals={props.onTerminals}
        onClient={setChosen}
        id={formId}
        collapsed={!shown()}
      />
    </div>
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

/**
 * «Ждёт вас» for the one agent: what it waits for and since when, then the
 * approvals of role control (control.md section 10).
 */
function AgentWaiting(props: {
  kind: Waiting | null;
  terminal: Common_Terminal | undefined;
  onOpen: () => void;
  approvals: readonly Common_ControlApproval[];
  actions: ControlActions | null;
  projectId: string;
  afterLast: () => () => HTMLElement | null | undefined;
}) {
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
      count={(props.kind ? 1 : 0) + props.approvals.length}
    >
      <Show when={props.kind}>
        {(kind) => (
          <ul class="ov-rows">
            <li>
              <button
                type="button"
                class="ov-row ov-waiting-row"
                onClick={() => props.onOpen()}
              >
                <ArrowRight />
                <span class="ov-row-main">
                  {props.terminal?.account_move_blocked
                    ? strings.terminal.role.moveBlocked(props.terminal.title)
                    : text.waiting[kind()]}
                </span>
                <span class="ov-row-meta">
                  {strings.overview.ago(minutes())}
                </span>
              </button>
            </li>
          </ul>
        )}
      </Show>
      <KeptConsents projectId={props.projectId} />
      <Show when={props.approvals.length > 0 && props.actions}>
        {(actions) => (
          <ApprovalRows
            approvals={props.approvals}
            actions={actions()}
            afterLast={props.afterLast}
          />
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
                      <LimitRing
                        name={windowName(window)}
                        percent={window.used_percent}
                        reached={window.reached}
                        resetsAt={window.resets_at}
                        note={
                          window.reached ? strings.usage.limits.reached : null
                        }
                        end={
                          window.resets_at
                            ? strings.overview.limits.reset(
                                strings.overview.when(window.resets_at),
                              )
                            : null
                        }
                      />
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
  /** The client chosen, for the row the form opened from. */
  onClient?: (client: Common_AccountClient) => void;
  /** The form's id, for the button that opens it. */
  id?: string;
  /**
   * The form is closed (ADE-73, the single agent's row); what blocks the
   * start still shows under the row.
   */
  collapsed?: boolean;
}) {
  const [client, setClient] = createSignal<Common_AccountClient>("claude_code");
  const [managed, setManaged] = createSignal(false);
  const [folder, setFolder] = createSignal("");
  const ids = {
    title: createUniqueId(),
    lead: createUniqueId(),
    client: createUniqueId(),
    account: createUniqueId(),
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
    if (start?.kind === "notInstalled") {
      if (client() === "claude_code" && managed())
        return accounts(client()).length === 0 ? text.noAccount : undefined;
      return text.notInstalled;
    }
    if (start?.kind === "none" && accounts(client()).length === 0)
      return text.noAccount;
    return undefined;
  };
  const busy = () => props.controls.busy();

  return (
    <>
      <form
        id={props.id}
        class="core-form single-agent-start"
        hidden={props.collapsed}
        aria-labelledby={ids.title}
        aria-describedby={ids.lead}
        onSubmit={(event) => {
          event.preventDefault();
          const values = new FormData(event.currentTarget);
          const account = String(values.get("account") ?? "");
          const model = String(values.get("model") ?? "").trim();
          const effort = String(values.get("effort") ?? "");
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
            ...(selected === "claude_code" && values.has("managed")
              ? { managed: true }
              : {}),
            cwd: folder
              ? { kind: "worktree", worktree_id: folder }
              : { kind: "project" },
            ...(account ? { account_id: account } : {}),
            ...(model ? { model } : {}),
            ...(effort ? { effort } : {}),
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
                  if (!supported.includes(selected)) return;
                  setClient(selected);
                  props.onClient?.(selected);
                }}
              />
            </div>
          </div>
          <Show when={client()} keyed>
            {(selected) => {
              const [account, setAccount] = createSignal("");
              const [model, setModel] = createSignal("");
              const [effort, setEffort] = createSignal("");
              const options = createModelOptions(props.controls.accounts, () =>
                props.open && !props.collapsed
                  ? {
                      client: selected,
                      project_id: props.controls.projectId(),
                      account_id: account() || undefined,
                    }
                  : undefined,
              );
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
                  <ModelPicker
                    options={options()}
                    model={model()}
                    effort={effort()}
                    onModel={(value) => {
                      setModel(value);
                      setEffort("");
                    }}
                    onEffort={setEffort}
                    modelName="model"
                    effortName="effort"
                    disabled={busy()}
                  />
                </>
              );
            }}
          </Show>
          <Show when={client() === "claude_code"}>
            <label class="single-agent-field">
              <input
                type="checkbox"
                name="managed"
                checked={managed()}
                onChange={(event) => setManaged(event.currentTarget.checked)}
              />
              {strings.terminal.dialogue.composer.enable}
            </label>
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
      </form>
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
    </>
  );
}
