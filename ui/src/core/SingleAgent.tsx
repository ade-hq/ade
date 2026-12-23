// Single-agent mode (adapters.md 9, ADE-65): the project's one agent on its
// «Обзор», where a team project shows its team. Before the first start a
// short form asks for the agent CLI, the account and the model, each set to
// what the launch order picks (accounts.md 3.1), so with one account the
// owner presses one button. Then, as v3-single (ADE-73): the agent's card
// beside what waits for you, and the agent's limits beside CI. The agent's
// terminal, as every other, is on «Терминалы»; «Диалог» opens its tab there with
// the dialogue in view (ADE-83).
import {
  PermissionWarning,
  RoleProfileFields,
  WorktreeSandboxField,
} from "./RoleControl";
import { shownLanguage, type RoleLanguage } from "./answer-language";
import { profilePatch, shownPermission } from "./role-permission";
import {
  For,
  Loading,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { SettingsSwitch } from "../components/SettingsSwitch";
import { moveBlockedText } from "./moves";
import { PastSessions, createPastSessions } from "./PastSessions";
import { NoAccount } from "../accounts/NoAccount";
import { createStarts } from "../accounts/StartAccounts";
import {
  ModelPicker,
  createModelOptions,
  heldModelOptions,
} from "../clients/ModelPicker";
import { ClientMark, ClientName } from "../clients/ClientMark";
import { HooksQuestion } from "../clients/HooksQuestion";
import type {
  Common_AccountClient,
  Common_AccountLimitWindow,
  Common_ControlApproval,
  Common_Terminal,
  Common_Waits,
  Owner_pages_proposal,
  Common_RolePermission,
} from "../ipc/wire.generated";
import type { AccountActions, ControlActions } from "../data/projects-source";
import { LimitRing } from "../overview/LimitRing";
import { Card } from "../overview/parts";
import { planReason, usePlanMode } from "../accounts/AccountPlanStatus";
import { CoreError, type CoreClient } from "../ipc/client";
import { Dropdown } from "../shell/Dropdown";
import { ArrowRight, ChevronRight, PlayIcon, UsersIcon } from "../shell/icons";
import { createPress } from "../shell/press";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import {
  useWaiting,
  type Waiting as WaitingList,
  type WaitingRows,
} from "../waiting/waiting";
import {
  ProposalRow,
  ReadFailed,
  Rows,
  keepFocus,
} from "../waiting/WaitingRows";
import { minutesSince, pendingApprovals } from "./approvals";
import {
  ApprovalRows,
  KeptConsents,
  keptConsents,
  useControlActions,
} from "./ApprovalRows";
import {
  accountName,
  changedAccount,
  createUnnamedPress,
  planClient,
  planItem,
  planPick,
  type LaunchPreview,
  unnamedReason,
} from "./launch-account";
import { createClientPrompts } from "./client-prompts";
import { StartError } from "./StartError";
import { createAction, ErrorMessage, PressNote, Progress } from "./parts";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import { ManagedLaunchNotice, RoleTabHeader } from "./RoleTabHeader";
import {
  adoptionReason,
  writesInDialogue,
  type RoleLaunchDefaults,
} from "./CoreRoleForm";
import type { RoleAdoption } from "./RoleAdoption";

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
  terminal?: Common_Terminal;
  startClient: Common_AccountClient;
  startSelection?: StartSelection;
  onStartClient: (client: Common_AccountClient) => void;
  adoption: RoleAdoption;
  modeHref: string;
  onMode: () => void;
  onOpenTerminal: (id: string) => void;
  /** Opens «Терминалы», where the terminals are. */
  onTerminals: () => void;
  /** The overview's blocks, under the agent's card. */
  children?: JSX.Element;
}) {
  const heading = createUniqueId();
  const { action, client } = props.controls;
  const roleTab = () => (props.terminal?.agent ? props.terminal : undefined);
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
  const waiting = () => roleTab()?.waits ?? null;
  // control.md section 10: the approvals agents need wait here too.
  const control = useControlActions();
  const owner = () => {
    const connected = client();
    return connected?.welcome.principal.kind === "owner"
      ? connected
      : undefined;
  };
  const approvals = createMemo(() => {
    const actions = control();
    return actions
      ? pendingApprovals(actions.approvals(), props.controls.projectId())
      : [];
  });
  // Its tab for agents is hidden, so this project's proposals stand here.
  const list = useWaiting();
  const proposals = createMemo(() => {
    const all = list?.proposals();
    const projectId = props.controls.projectId();
    return all
      ? {
          ...all,
          rows: all.rows.filter((row) => row.project_id === projectId),
          failed: all.failed.filter((id) => id === projectId),
        }
      : null;
  });
  const anyWaiting = () =>
    waiting() !== null ||
    approvals().length > 0 ||
    Boolean(proposals()?.rows.length || proposals()?.failed.length) ||
    keptConsents(props.controls.projectId()).length > 0;
  let top: HTMLDivElement | undefined;
  const noteFocus = keepFocus(
    () => top,
    () => proposals()?.rows.map((row) => row.id) ?? [],
    () =>
      top?.querySelector<HTMLElement>(
        ".ov-agent-waiting h3, .single-agent-waiting-none",
      ),
  );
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
        onFocusIn={noteFocus}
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
                  <Show
                    when={
                      props.terminal?.hand_session?.client && props.terminal
                    }
                    fallback={
                      <AgentIdle
                        controls={props.controls}
                        open={props.open}
                        client={props.startClient}
                        selection={props.startSelection}
                        onClient={props.onStartClient}
                        onTerminals={props.onTerminals}
                      />
                    }
                  >
                    {(terminal) => (
                      <HandAgent
                        terminal={terminal()}
                        controls={props.controls}
                        adoption={props.adoption}
                        open={props.open}
                        onOpen={() => props.onOpenTerminal(terminal().id)}
                      />
                    )}
                  </Show>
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
            {(error) => (
              <StartError
                controls={props.controls}
                error={error()}
                texts={() => adoptionReason(error())}
              />
            )}
          </Show>
          <div class="role-tab-mode">
            <span class="role-tab-mode-name">
              <UsersIcon />
              {text.mode}
            </span>
            <Show
              when={control()}
              fallback={
                <Show when={owner()} keyed>
                  {(connected) => (
                    <OwnerTeamSwitch
                      client={connected}
                      projectId={props.controls.projectId()}
                    />
                  )}
                </Show>
              }
            >
              <a
                class="quiet role-tab-team"
                href={props.modeHref}
                onClick={(event) => {
                  followInApp(event, props.modeHref);
                  if (event.defaultPrevented) props.onMode();
                }}
              >
                {text.team}
                <ChevronRight />
              </a>
            </Show>
          </div>
          <Show when={!anyWaiting()}>
            {/* Where focus goes once the last approval leaves «Ждёт вас». */}
            <p class="single-agent-waiting-none" tabindex="-1">
              {text.waitingNone}
            </p>
          </Show>
        </div>
        <Show when={anyWaiting()}>
          <AgentWaiting
            wait={waiting()}
            terminal={roleTab()}
            onOpen={toDialog}
            approvals={approvals()}
            actions={control()}
            projectId={props.controls.projectId()}
            proposals={proposals()}
            waiting={list}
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

function OwnerTeamSwitch(props: { client: CoreClient; projectId: string }) {
  const [confirming, setConfirming] = createSignal(false);
  const action = createAction(undefined);
  const confirmationId = createUniqueId();
  let trigger: HTMLButtonElement | undefined;
  let cancel: HTMLButtonElement | undefined;

  function dismiss() {
    if (action.running()) return;
    action.clear();
    setConfirming(false);
    onSettled(() => trigger?.focus());
  }

  async function enableTeam() {
    if (action.running()) return;
    const changed = await action.run(() =>
      props.client.request("settings.set", {
        id: "agent_mode",
        value: "team",
        project_id: props.projectId,
      }),
    );
    if (changed) setConfirming(false);
  }

  return (
    <>
      <button
        type="button"
        class="quiet role-tab-team"
        ref={(element) => (trigger = element)}
        aria-expanded={confirming() ? "true" : "false"}
        aria-controls={confirming() ? confirmationId : undefined}
        disabled={action.running()}
        onClick={() => {
          if (confirming()) dismiss();
          else {
            setConfirming(true);
            onSettled(() => cancel?.focus());
          }
        }}
      >
        {text.team}
        <ChevronRight />
      </button>
      <Show when={confirming()}>
        <div
          class="core-confirm"
          id={confirmationId}
          role="group"
          aria-label={text.teamQuestion}
          aria-busy={action.running() ? "true" : "false"}
          onKeyDown={(event) => {
            if (event.key === "Escape") dismiss();
          }}
        >
          <p>{text.teamEffect}</p>
          <button
            type="button"
            class="primary"
            disabled={action.running()}
            onClick={() => void enableTeam()}
          >
            {text.teamConfirm}
          </button>
          <button
            type="button"
            class="quiet"
            ref={(element) => (cancel = element)}
            disabled={action.running()}
            onClick={dismiss}
          >
            {strings.terminal.role.cancel}
          </button>
          <Show when={action.error()}>
            {(error) => <ErrorMessage error={error()} plain />}
          </Show>
        </div>
      </Show>
    </>
  );
}

/**
 * ADE-73 (v3-single): the agent before its start is one row, its client, the
 * model and its state; «Запустить» opens the form under it.
 */
export function AgentIdle(props: {
  controls: ProjectTerminalActions;
  open: boolean;
  client: Common_AccountClient;
  selection?: StartSelection;
  onClient: (client: Common_AccountClient) => void;
  onTerminals?: () => void;
  compact?: boolean;
}) {
  const formId = createUniqueId();
  const [shown, setShown] = createSignal(false);
  let box: HTMLDivElement | undefined;
  return (
    <div class="single-agent-idle" ref={(element) => (box = element)}>
      <div class="single-agent-row">
        <Show when={!props.compact}>
          <span class="role-tab-tile" aria-hidden="true">
            <ClientMark client={props.client} />
          </span>
          <div class="single-agent-row-who">
            <span class="single-agent-row-client">
              <ClientName client={props.client}>
                {strings.accounts.clients[props.client]}
              </ClientName>
              <span class="muted"> · {text.modelDefault}</span>
            </span>
            <span class="single-agent-idle-state">{text.idle}</span>
          </div>
        </Show>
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
            // Keep the submit button focused while history or the account loads.
            if (opening)
              onSettled(() =>
                (
                  box?.querySelector<HTMLElement>(
                    '.single-agent-start button[type="submit"]:enabled',
                  ) ??
                  box?.querySelector<HTMLElement>(
                    '.single-agent-start [role="combobox"]',
                  )
                )?.focus(),
              );
          }}
        >
          <PlayIcon />
          {text.open}
        </button>
      </div>
      <Show when={props.open}>
        <StartForm
          controls={props.controls}
          open={props.open}
          onTerminals={props.onTerminals}
          selectedClient={props.client}
          selection={props.selection}
          onClient={props.onClient}
          id={formId}
          collapsed={!shown()}
        />
      </Show>
    </div>
  );
}

function HandAgent(props: {
  terminal: Common_Terminal;
  controls: ProjectTerminalActions;
  adoption: RoleAdoption;
  open: boolean;
  onOpen: () => void;
}) {
  const live = strings.team.roster.live;
  const client = () => props.terminal.hand_session!.client!;
  const [pending, setPending] = createSignal<RoleLaunchDefaults>();
  const press = createPress();
  const options = heldModelOptions(
    createModelOptions(props.controls.accounts, () => {
      const defaults = pending();
      return defaults?.resume && defaults.account_id
        ? { client: defaults.client, account_id: defaults.account_id }
        : undefined;
    }),
    press.hold,
  );
  let confirmStop: HTMLInputElement | undefined;
  let adoptButton: HTMLButtonElement | undefined;
  const adoption = props.adoption.forTerminal(
    () => props.terminal,
    client,
    (_button, defaults) => {
      props.controls.action.clear();
      setPending(defaults);
      if (defaults.resume) onSettled(() => confirmStop?.focus());
    },
  );
  const canAdopt = () =>
    !props.controls.roleTab() &&
    ["owner", "phone"].includes(
      props.controls.client()?.welcome.principal.kind ?? "",
    );
  createEffect(
    () =>
      JSON.stringify([
        props.terminal.id,
        props.terminal.generation,
        props.terminal.hand_session,
      ]),
    () => setPending(undefined),
  );
  return (
    <div class="single-agent-idle">
      <div class="single-agent-row">
        <span class="role-tab-tile" aria-hidden="true">
          <ClientMark client={client()} />
        </span>
        <div class="single-agent-row-who">
          <span class="single-agent-row-client">
            <ClientName client={client()}>
              {strings.accounts.clients[client()]}{" "}
              {strings.team.global.handStarted.toLocaleLowerCase(
                strings.locale,
              )}
            </ClientName>
          </span>
          <button type="button" class="quiet" onClick={props.onOpen}>
            {text.openTerminal(props.terminal.title)}
          </button>
        </div>
        <Show when={canAdopt() && adoption.visible() && !pending()}>
          <button
            type="button"
            class="primary"
            ref={(element) => (adoptButton = element)}
            disabled={props.controls.busy() || props.adoption.checking()}
            aria-describedby={adoption.reason() ? adoption.id : undefined}
            onClick={(event) => void adoption.check(event.currentTarget)}
          >
            {adoption.label(text.adopt, text.startNew)}
          </button>
        </Show>
      </div>
      <Show when={adoption.reason()}>
        {(reason) => (
          <p id={adoption.id} class="muted" role="status">
            {reason()}
          </p>
        )}
      </Show>
      <Show when={pending()}>
        {(defaults) => (
          <Show
            when={defaults().resume}
            fallback={
              <StartForm
                controls={props.controls}
                open={props.open}
                initialClient={defaults().client}
                onTerminals={props.onOpen}
              />
            }
          >
            {(resume) => (
              <form
                class="core-form"
                onPointerDown={press.begin}
                onSubmit={(event) => {
                  event.preventDefault();
                  if (!new FormData(event.currentTarget).has("confirm_stop"))
                    return;
                  props.controls.mutateRole("agent.start", {
                    project_id: props.controls.projectId(),
                    role: { key: "agent", title: strings.terminal.role.title },
                    client: defaults().client,
                    resume_from_session: { ...resume(), confirm_stop: true },
                  });
                }}
              >
                <p>
                  {resume().session_id
                    ? strings.team.global.adoptionHint
                    : strings.team.global.adoptionFreshHint}
                </p>
                <label class="choice">
                  <input
                    type="checkbox"
                    name="confirm_stop"
                    required
                    ref={(element) => (confirmStop = element)}
                  />
                  <span>{live.confirmStop}</span>
                </label>
                <p class="muted">{live.confirmStopHint}</p>
                <HooksQuestion live={options} />
                <div class="core-form-actions">
                  <button
                    type="submit"
                    class="primary"
                    disabled={props.controls.busy()}
                  >
                    {text.adopt}
                  </button>
                  <button
                    type="button"
                    class="quiet"
                    onClick={() => {
                      setPending(undefined);
                      onSettled(() => adoptButton?.focus());
                    }}
                  >
                    {strings.terminal.role.cancel}
                  </button>
                </div>
              </form>
            )}
          </Show>
        )}
      </Show>
    </div>
  );
}

/** What the agent waits for the owner with, in the words of its own page. */
function waitText(terminal: Common_Terminal, wait: Common_Waits): string {
  switch (wait.reason) {
    case "move_blocked":
      return moveBlockedText(terminal);
    case "hooks_question":
      return strings.terminal.role.hookStatus.asksShort;
    default:
      return text.waiting[wait.reason];
  }
}

/**
 * «Ждёт вас» for the one agent: what it waits for and since when, then the
 * approvals of role control (control.md section 10).
 */
function AgentWaiting(props: {
  wait: Common_Waits | null;
  terminal: Common_Terminal | undefined;
  onOpen: () => void;
  approvals: readonly Common_ControlApproval[];
  actions: ControlActions | null;
  projectId: string;
  /** This project's part of what waits over all projects. */
  proposals: WaitingRows<Owner_pages_proposal> | null;
  waiting: WaitingList | null;
  afterLast: () => () => HTMLElement | null | undefined;
}) {
  return (
    <Card
      area="agent-waiting"
      title={strings.overview.waiting.title}
      count={
        (props.wait ? 1 : 0) +
        props.approvals.length +
        (props.proposals?.rows.length ?? 0)
      }
    >
      <Show when={props.wait}>
        {(wait) => (
          <ul class="ov-rows">
            <li>
              <button
                type="button"
                class="ov-row ov-waiting-row"
                onClick={() => props.onOpen()}
              >
                <ArrowRight />
                <span class="ov-row-main">
                  {props.terminal && waitText(props.terminal, wait())}
                </span>
                <span class="ov-row-meta">
                  {strings.overview.ago(minutesSince(wait().since))}
                </span>
              </button>
            </li>
          </ul>
        )}
      </Show>
      <Show when={props.waiting}>
        {(waiting) => (
          <>
            <Show when={props.proposals?.failed.length}>
              <ReadFailed
                said={strings.waiting.failed.proposals(
                  waiting().projectName(props.projectId) ?? "",
                )}
                onRetry={() => waiting().retry(props.projectId)}
              />
            </Show>
            <Show when={props.proposals?.rows.length}>
              <Rows
                rows={props.proposals?.rows ?? []}
                label={strings.waiting.kinds.proposals}
              >
                {(row) => <ProposalRow proposal={row()} waiting={waiting()} />}
              </Rows>
            </Show>
          </>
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

type StartSelection = {
  id?: string;
  reason?: string;
  managed?: true;
  /** The plan's own answer: the account with the client and the model it starts. */
  preview?: LaunchPreview;
  /** Asks the core once more; this answer stands until then. */
  again: () => void;
};

export function createSingleStartSelection(
  controls: ProjectTerminalActions,
  startClient: () => Common_AccountClient,
  open: () => boolean,
) {
  const [selection, setSelection] = createSignal<StartSelection>();
  const [asked, setAsked] = createSignal(0);
  const again = () => setAsked((times) => times + 1);
  const { accounts, projectId } = controls;
  let previousActions: AccountActions | null = null;
  let previousClient: Common_AccountClient | undefined;
  createEffect(
    () => ({
      actions: open() ? accounts() : null,
      client: startClient(),
      version: accounts()?.projectRevision(projectId()),
      accounts: accounts()?.list(),
      refusal: controls.operationError(),
      asked: asked(),
    }),
    ({ actions, client }) => {
      // Account and plan events refresh the selection without clearing the rings.
      if (actions !== previousActions || client !== previousClient)
        setSelection(undefined);
      previousActions = actions;
      previousClient = client;
      if (!actions) return;
      let active = true;
      async function select() {
        if (!actions) return;
        try {
          const project_id = projectId();
          if (actions.planAvailable()) {
            const saved = await actions.getPlan(project_id);
            if (!active) return;
            if (saved.mode === "managed") {
              const preview = await actions.previewPlan({
                project_id,
                target: "new_agent",
              });
              if (active) {
                setSelection({
                  again,
                  managed: true,
                  id: preview.next?.account_id,
                  preview,
                  reason: preview.reason
                    ? planReason(preview.reason)
                    : undefined,
                });
              }
              return;
            }
          }
          const { account } = await actions.resolve({ project_id, client });
          if (active) setSelection({ again, id: account.id });
        } catch (error) {
          if (!active) return;
          if (error instanceof CoreError) {
            if (error.code === "no_account") {
              setSelection({
                again,
                reason: text.limitsNoAccount(strings.accounts.clients[client]),
              });
              return;
            }
            const { account_id, reason } = error.payload.details;
            if (typeof account_id === "string") {
              setSelection({
                again,
                id: account_id,
                reason:
                  typeof reason === "string" ? planReason(reason) : undefined,
              });
              return;
            }
          }
          setSelection({ again, reason: text.limitsUnavailable });
        }
      }
      void select();
      return () => {
        active = false;
      };
    },
  );
  return selection;
}

/** The bound account, or the core's selection for the next start. */
export function AgentLimits(props: {
  controls: ProjectTerminalActions;
  terminal?: Common_Terminal;
  selection?: StartSelection;
}) {
  const actions = props.controls.accounts;
  const boundId = () =>
    props.terminal?.agent
      ? props.terminal.accounts?.[0]?.account_id
      : props.terminal?.hand_session?.account_id;
  const account = () =>
    actions()
      ?.list()
      .find(
        (entry) =>
          entry.id === (props.terminal ? boundId() : props.selection?.id),
      );
  const settings = (reason: string) => {
    const href = settingsHref("accounts");
    return (
      <p class="no-account muted">
        {reason}{" "}
        <a href={href} onClick={(event) => followInApp(event, href)}>
          {text.limitsSettings}
        </a>
      </p>
    );
  };
  const missing = () => {
    if (props.terminal) return text.limitsUnknownAccount;
    if (!actions()) return text.limitsUnavailable;
    return (
      props.selection?.reason ??
      (props.selection ? text.limitsUnavailable : text.limitsLoading)
    );
  };
  return (
    <Card area="limits" title={text.limits}>
      <Show
        when={account()}
        fallback={
          missing() === text.limitsLoading ? (
            <p class="muted">{missing()}</p>
          ) : (
            settings(missing())
          )
        }
      >
        {(current) => (
          <div class="ov-agent-limits">
            <span class="ov-limit-name" translate="no" title={current().label}>
              {current().label}
            </span>
            <Show
              when={
                current().sign_in.state !== "signed_out" &&
                current().sign_in.state !== "expired" &&
                (current().limits?.windows.length ?? 0) > 0
              }
              fallback={settings(
                current().sign_in.state === "signed_out" ||
                  current().sign_in.state === "expired"
                  ? text.limitsSignedOut
                  : (props.selection?.reason ?? text.limitsNoReading),
              )}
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
  onTerminals?: () => void;
  /** After the start is sent, as a team moves to «Терминалы». */
  onStarted?: () => void;
  /** The client chosen, for the row the form opened from. */
  onClient?: (client: Common_AccountClient) => void;
  selectedClient?: Common_AccountClient;
  initialClient?: Common_AccountClient;
  selection?: StartSelection;
  /** The form's id, for the button that opens it. */
  id?: string;
  /**
   * The form is closed (ADE-73, the single agent's row); what blocks the
   * start still shows under the row.
   */
  collapsed?: boolean;
}) {
  const [ownClient, setClient] = createSignal<Common_AccountClient>(
    props.initialClient ?? "claude_code",
  );
  const client = () => props.selectedClient ?? ownClient();
  const press = createPress();
  const past = createPastSessions(
    props.controls,
    () => (props.open && !props.collapsed ? client() : undefined),
    press.hold,
  );
  /** Read here where the page around the form does not show the selection itself. */
  const ownSelection =
    "selection" in props
      ? undefined
      : createSingleStartSelection(
          props.controls,
          client,
          () => props.open && !props.collapsed,
        );
  const selection = () => props.selection ?? ownSelection?.();
  const [managed, setManaged] = createSignal(false);
  const [folder, setFolder] = createSignal("");
  const [sandbox, setSandbox] = createSignal<"off" | "worktree">();
  const mode = () => sandbox() ?? props.controls.savedSandbox("agent");
  const [language, setLanguage] = createSignal<RoleLanguage>();
  const [permission, setPermission] = createSignal<Common_RolePermission>();
  const saved = () => props.controls.savedProfile("agent", startClient());
  const linkedFolder = () => {
    const source = past.selected();
    const id = source ? source.worktree_id : folder();
    return props.controls.worktrees().find((tree) => tree.id === id)?.id;
  };
  const linked = () => linkedFolder() !== undefined;
  const sandboxBlocked = () =>
    mode() === "worktree" &&
    (!props.controls.worktreeSandbox()?.available || !linked());
  const ids = {
    title: createUniqueId(),
    lead: createUniqueId(),
    client: createUniqueId(),
    account: createUniqueId(),
    planPick: createUniqueId(),
    folder: createUniqueId(),
    warning: createUniqueId(),
    reason: createUniqueId(),
  };
  const starts = createStarts(
    props.controls.accounts,
    props.controls.projectId,
    supported,
    () => props.open && !selection()?.managed,
  );
  const resolved = () =>
    starts.starts()?.find((entry) => entry.client === client())?.start;
  const accounts = (selected: Common_AccountClient) =>
    (props.controls.accounts()?.list() ?? []).filter(
      (account) => account.client === selected,
    );
  const [asked, setAsked] = createSignal(0);
  const planMode = usePlanMode({
    actions: props.controls.accounts,
    projectId: props.controls.projectId,
    asked,
  });
  /** The core has not named the account yet, so the form starts nothing. */
  const naming = () =>
    planMode() === "loading" ||
    (planMode() === "managed" && selection() === undefined);
  /** ADE-485: the plan's account; the core's answer to the last press is the newer one. */
  const plannedAccount = () =>
    selection()?.managed
      ? (changedAccount(props.controls.operationError()) ?? selection()?.id)
      : undefined;
  // The press sends the account the form showed; the core refuses a changed one.
  const shownPlanned = press.hold(plannedAccount);
  /** The account picked by name, which the field's client keeps to itself. */
  const [picked, setPicked] = createSignal<{
    client: Common_AccountClient;
    id: string;
  }>();
  const account = () => {
    const choice = picked();
    return choice?.client === client() ? choice.id : "";
  };
  const unnamed = createUnnamedPress(
    () =>
      planMode() !== "none" &&
      !past.selected() &&
      !account() &&
      !plannedAccount(),
  );
  const unnamedWhy = press.hold(() =>
    unnamed.waiting() && !naming()
      ? unnamedReason(selection()?.preview)
      : undefined,
  );
  /**
   * On the plan's item the plan sets the client, the model and the effort. The selection reads the
   * plan apart from the mode, so it decides where the mode's own read failed.
   */
  const byPlan = press.hold(
    () =>
      (planMode() === "managed" ||
        (planMode() === "unknown" && Boolean(selection()?.managed))) &&
      !past.selected() &&
      !account(),
  );
  /** The client a press starts, which the rest of the form follows. */
  const startClient = press.hold(
    () =>
      (byPlan() &&
        planClient(
          selection()?.preview?.next,
          plannedAccount(),
          props.controls.accounts()?.list(),
        )) ||
      client(),
  );
  // ADE-550: what «Как у клиента» means for the start that a press would make.
  const clientPrompts = press.hold(
    createClientPrompts({
      client: props.controls.client,
      resumes: () => Boolean(past.selected()),
      args: () => {
        if (!props.open || props.collapsed || naming()) return undefined;
        const source = past.selected();
        const from = source
          ? (past.destination() ?? source.account_id)
          : account() || shownPlanned();
        const worktree = linkedFolder();
        return {
          client: startClient(),
          project_id: props.controls.projectId(),
          ...(from ? { account_id: from } : {}),
          cwd: worktree
            ? { kind: "worktree", worktree_id: worktree }
            : { kind: "project" },
          ...(managed() && writesInDialogue(startClient())
            ? { managed: true }
            : {}),
        };
      },
    }),
  );
  const launchOrder = () => {
    if (selection()?.managed) {
      const nameOf = (id: string) => accountName(props.controls.accounts(), id);
      const id = plannedAccount();
      return id
        ? strings.core.launchAccount.byPlan(nameOf(id))
        : planItem(selection()?.preview, nameOf);
    }
    const start = resolved();
    return start?.kind === "account"
      ? text.launchOrderAccount(start.label)
      : text.launchOrder;
  };
  /** What stops the default start before the core is asked. */
  const blocked = () => {
    if (selection()?.managed) return undefined;
    const start = resolved();
    if (start?.kind === "notInstalled") {
      if (client() === "claude_code" && managed())
        return !past.selected() && accounts(client()).length === 0
          ? text.noAccount
          : undefined;
      return text.notInstalled;
    }
    if (
      !past.selected() &&
      start?.kind === "none" &&
      accounts(client()).length === 0
    )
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
        onPointerDown={press.begin}
        onSubmit={(event) => {
          event.preventDefault();
          if (
            past.loading() ||
            busy() ||
            blocked() ||
            sandboxBlocked() ||
            naming()
          )
            return;
          const values = new FormData(event.currentTarget);
          const resume = past.resume();
          const account = resume
            ? past.destination()
            : String(values.get("account") ?? "");
          const model = String(values.get("model") ?? "").trim();
          const effort = String(values.get("effort") ?? "");
          const folder = String(values.get("folder") ?? "");
          const selected = startClient();
          const expected = shownPlanned();
          // The plan may give an account by now, with a client nobody saw: this press only asks.
          if (!resume && !account && planMode() !== "none" && !expected) {
            setAsked((times) => times + 1);
            selection()?.again();
            unnamed.made();
            return;
          }
          props.controls.mutateRole(
            "agent.start",
            {
              project_id: props.controls.projectId(),
              role: {
                key: "agent",
                title:
                  selected === "codex"
                    ? strings.accounts.clients.codex
                    : strings.terminal.role.title,
              },
              client: selected,
              ...(sandbox() ? { sandbox: mode() } : {}),
              ...profilePatch(selected, saved(), {
                language: language(),
                permission: permission(),
              }),
              ...(writesInDialogue(selected) && managed()
                ? { managed: true }
                : {}),
              ...(resume
                ? { resume_past: resume }
                : {
                    cwd: folder
                      ? { kind: "worktree" as const, worktree_id: folder }
                      : { kind: "project" as const },
                  }),
              ...(account
                ? { account_id: account }
                : !resume && expected
                  ? { expect_account_id: expected }
                  : {}),
              ...(model ? { model } : {}),
              ...(effort ? { effort } : {}),
            },
            resume ? props.onStarted : undefined,
            resume ? past.refresh : undefined,
          );
          if (!resume) props.onStarted?.();
        }}
      >
        <div class="single-agent-start-head">
          <h5 id={ids.title}>{strings.terminal.role.title}</h5>
          <Show when={props.onTerminals}>
            <button type="button" class="quiet" onClick={props.onTerminals}>
              {text.terminals}
            </button>
          </Show>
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
                  setPicked(undefined);
                  props.onClient?.(selected);
                }}
              />
            </div>
          </div>
          <Show when={client()} keyed>
            {(selected) => {
              const [model, setModel] = createSignal("");
              const [effort, setEffort] = createSignal("");
              const options = heldModelOptions(
                createModelOptions(props.controls.accounts, () =>
                  props.open && !props.collapsed
                    ? {
                        ...(byPlan() && shownPlanned()
                          ? {
                              client: startClient(),
                              account_id: shownPlanned(),
                            }
                          : {
                              client: selected,
                              account_id: past.selected()
                                ? (past.destination() ??
                                  past.selected()?.account_id ??
                                  undefined)
                                : account() || undefined,
                            }),
                        project_id: props.controls.projectId(),
                      }
                    : undefined,
                ),
                press.hold,
              );
              const planLine = press.hold(() =>
                byPlan()
                  ? planPick(
                      selection()?.preview?.next,
                      plannedAccount(),
                      options.options()?.models,
                    )
                  : undefined,
              );
              return (
                <>
                  <Show when={!past.selected()}>
                    <div class="single-agent-field">
                      <label for={ids.account}>{text.account}</label>
                      <Dropdown
                        id={ids.account}
                        class="start-account"
                        label={text.account}
                        describedBy={planLine() ? ids.planPick : undefined}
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
                        onChange={(id) => setPicked({ client: selected, id })}
                      />
                      <Show when={planLine()}>
                        {(line) => (
                          <small id={ids.planPick} class="handover-why">
                            {line()}
                          </small>
                        )}
                      </Show>
                    </div>
                  </Show>
                  <ModelPicker
                    live={options}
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
                    planned={byPlan()}
                  />
                  <HooksQuestion live={options} />
                </>
              );
            }}
          </Show>
          <div class="worktree-sandbox-row">
            <WorktreeSandboxField
              value={mode()}
              capability={props.controls.worktreeSandbox()}
              busy={busy()}
              linked={linked()}
              fixedCheckout={Boolean(past.selected())}
              change={setSandbox}
            />
            <Show when={!past.selected()}>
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
            </Show>
            <RoleProfileFields
              client={startClient()}
              language={shownLanguage(
                startClient(),
                saved().language,
                language(),
              )}
              permission={shownPermission(
                startClient(),
                saved().permission,
                permission(),
              )}
              busy={busy()}
              folderTrustOff={props.controls.folderTrustOff()}
              clientPrompts={clientPrompts()}
              warningId={ids.warning}
              changeLanguage={setLanguage}
              changePermission={setPermission}
            />
          </div>
          <PermissionWarning
            id={ids.warning}
            client={startClient()}
            value={shownPermission(
              startClient(),
              saved().permission,
              permission(),
            )}
            folderTrustOff={props.controls.folderTrustOff()}
            clientPrompts={clientPrompts()}
          />
          <Show when={writesInDialogue(startClient())}>
            <SettingsSwitch
              class="single-agent-managed"
              label={strings.terminal.dialogue.composer.enable}
              checked={managed()}
              onChange={setManaged}
              disabled={busy()}
            />
          </Show>
        </div>
        <PastSessions picker={past} disabled={busy()} />
        <div class="core-form-actions">
          <button
            type="submit"
            class="primary"
            disabled={busy() || Boolean(blocked()) || sandboxBlocked()}
            aria-disabled={past.loading() || naming() ? "true" : undefined}
            aria-busy={past.loading() || naming() ? "true" : undefined}
            aria-describedby={
              blocked() || unnamedWhy() ? ids.reason : undefined
            }
          >
            <ClientMark client={startClient()} />
            {past.selected()
              ? strings.terminal.past.submit
              : startClient() === "codex"
                ? strings.shell.palette.actions.launchCodex
                : text.start}
          </button>
        </div>
      </form>
      <Show when={!props.collapsed && blocked()}>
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
      <Show when={!props.collapsed && !blocked() && unnamedWhy()}>
        {(why) => (
          <PressNote id={ids.reason} presses={asked()}>
            {why()}
          </PressNote>
        )}
      </Show>
    </>
  );
}
