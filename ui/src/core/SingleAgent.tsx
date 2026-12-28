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
  ClientStays,
} from "./RoleControl";
import { shownLanguage } from "./answer-language";
import { profilePatch, shownPermission } from "./role-permission";
import {
  createSingleStartSelection,
  type StartSelection,
} from "./start-selection";
import {
  For,
  Loading,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  untrack,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { SettingsSwitch } from "../components/SettingsSwitch";
import { moveBlockedText } from "./moves";
import { refusedAgain, waitSentence } from "../waiting/agent-wait";
import { PastSessions, createPastSessions } from "./PastSessions";
import {
  accountChoice,
  createStartDraft,
  folderChoice,
  goneAccount,
  goneChoice,
  goneOption,
  type HandDraft,
  type StartDraft,
} from "./start-draft";
import { NoAccount } from "../accounts/NoAccount";
import { RoleFieldRow } from "./RoleFieldRow";
import { LocalServerField } from "./LocalServerField";
import { createStarts } from "../accounts/StartAccounts";
import {
  ModelPicker,
  createModelOptions,
  heldModelOptions,
} from "../clients/ModelPicker";
import { createClientChoice } from "../clients/ClientChoice";
import { ClientMark, ClientName } from "../clients/ClientMark";
import { modelName } from "../clients/model-name";
import { HooksQuestion } from "../clients/HooksQuestion";
import type {
  Common_AccountClient,
  Common_AccountLimitWindow,
  Common_AdapterRole,
  Common_ControlApproval,
  Common_Terminal,
  Common_Waits,
  Owner_pages_proposal,
} from "../ipc/wire.generated";
import type { ControlActions } from "../data/projects-source";
import { neverSent } from "../data/start-reason";
import { LimitRing } from "../overview/LimitRing";
import { goesOnLine } from "../overview/limit-move";
import type { Ring } from "../overview/limit-rings";
import { Card, NoData } from "../overview/parts";
import { SavedRoleStart } from "./SavedRoleStart";
import { createWaitingLaunch, lacksModel } from "./waiting-launch";
import { usePlanRead } from "../accounts/AccountPlanStatus";
import type { CoreClient } from "../ipc/client";
import { Dropdown } from "../shell/Dropdown";
import { ArrowRight, ChevronRight, PlayIcon, UsersIcon } from "../shell/icons";
import {
  createPointerPress,
  createPress,
  dropRepeatedEnter,
} from "../shell/press";
import { followInApp, settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import { createMinuteClock } from "../team/stop";
import { roleTitle, singleTitle } from "../wizard/creation";
import { windowGroup } from "../usage/texts";
import { previewLimitLeft } from "../accounts/limit-left";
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
  KeptNotes,
  keptNotes,
  useControlActions,
} from "./ApprovalRows";
import {
  antigravityCloudWarning,
  accountCostHint,
  accountName,
  launchChargeTerms,
  accountOptions,
  describeAccountLimit,
  limitDetails,
  previewAccountHint,
  accountsOf,
  changedOn,
  clientAtLimit,
  createClientPick,
  createNamedModel,
  createUnnamedPress,
  planClient,
  chargedHint,
  chargeCheckHint,
  planItem,
  planPick,
  type LaunchPair,
  unnamedReason,
  usesAccountLaunchOrder,
} from "./launch-account";
import { createStartAccountCheck } from "./legacy-launch";
import {
  createChargeProgress,
  createEarlyChargeCheck,
  pressChargeAccount,
  previewChargeAccounts,
} from "./launch-charge-check";
import { createClientPrompts } from "./client-prompts";
import { StartError } from "./StartError";
import {
  createAction,
  ActionError,
  ChooseLaunchAccount,
  createAnswerView,
  PressNote,
  Progress,
  useAway,
} from "./parts";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import type { RolePlaces } from "./RolePlace";
import { ManagedLaunchNotice, RoleTabHeader } from "./RoleTabHeader";
import { adoptionText, writesInDialogue } from "./CoreRoleForm";
import type { RoleAdoption } from "./RoleAdoption";

const text = strings.terminal.single;

export function SingleAgent(props: {
  controls: ProjectTerminalActions;
  /** The overview is on screen: ask the core. */
  open: boolean;
  terminal?: Common_Terminal;
  waitingRole?: Common_AdapterRole;
  startClient: Common_AccountClient;
  /** The client the person picked for the start; `undefined`: nobody did. */
  pickedClient: Common_AccountClient | undefined;
  startSelection?: StartSelection;
  onStartClient: (client: Common_AccountClient | undefined) => void;
  adoption: RoleAdoption;
  modeHref: string;
  onMode: () => void;
  onOpenTerminal: (id: string) => void;
  /** Opens «Терминалы», where the terminals are. */
  onTerminals: () => void;
  /** Where the agent works, for its «⋯». */
  places?: RolePlaces;
  /** What the start form holds, whatever becomes of the form. */
  draft: StartDraft;
  /** The same for the form in place of a hand-run agent. */
  handDraft: HandDraft;
  /** The overview's blocks, under the agent's card. */
  children?: JSX.Element;
}) {
  const heading = createUniqueId();
  const { action, client } = props.controls;
  const answer = createAnswerView(action.error, action.running);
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
  const away = useAway();
  /** The card's own «нет данных» says already that there is no connection. */
  const refusal = () => {
    const error = props.controls.pageError();
    return !client() && neverSent(error) ? null : error;
  };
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
    keptNotes(props.controls.projectId()).length > 0;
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
          <Show
            when={client()}
            // ADE-651: a bare line stood here in the agent's place.
            fallback={<NoData text={strings.usage.problems.offline} />}
          >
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
                      <Show
                        when={props.waitingRole}
                        fallback={
                          <AgentIdle
                            controls={props.controls}
                            open={props.open}
                            client={props.startClient}
                            picked={props.pickedClient}
                            selection={props.startSelection}
                            onClient={props.onStartClient}
                            onTerminals={props.onTerminals}
                            draft={props.draft}
                          />
                        }
                      >
                        {(role) => (
                          <SavedSingleAgent
                            controls={props.controls}
                            open={props.open}
                            role={role()}
                          />
                        )}
                      </Show>
                    }
                  >
                    {(terminal) => (
                      <HandAgent
                        terminal={terminal()}
                        controls={props.controls}
                        adoption={props.adoption}
                        open={props.open}
                        draft={props.handDraft}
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
                    startRefused={Boolean(refusal())}
                    single
                    places={props.places}
                    onDialog={toDialog}
                    onScreen={toScreen}
                  />
                )}
              </Show>
            </Show>
          </Show>
          <ManagedLaunchNotice controls={props.controls} answer={answer} />
          <Show
            when={
              !props.controls.managedPreparing() &&
              !props.controls.checkingCharges()
            }
          >
            <Progress
              action={action}
              what={strings.terminal[props.controls.activity()]}
            />
          </Show>
          <Show when={refusal()}>
            {(error) => (
              <div class="press-answer" ref={answer.place}>
                <StartError
                  controls={props.controls}
                  error={error()}
                  texts={adoptionText}
                />
              </div>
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
              {away() ? text.waitingUnknown : text.waitingNone}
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
            onTerminal={props.onOpenTerminal}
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
          <ActionError action={action} plain />
        </div>
      </Show>
    </>
  );
}

/**
 * ADE-73 (v3-single): the agent before its start is one row, its client, the
 * model and its state; «Запустить» opens the form under it.
 */
export function SavedSingleAgent(props: {
  controls: ProjectTerminalActions;
  open: boolean;
  role: Common_AdapterRole;
}) {
  const press = createPress();
  const launch = createWaitingLaunch(
    props.controls,
    () => props.role,
    press.hold,
    true,
  );
  return (
    <div class="single-agent-idle" onPointerDown={press.begin}>
      <div class="single-agent-row">
        <span class="role-tab-tile" aria-hidden="true">
          <ClientMark client={props.role.client} />
        </span>
        <div class="single-agent-row-who">
          <span class="single-agent-row-client">
            <ClientName client={props.role.client}>
              {strings.accounts.clients[props.role.client]}
              <Show when={!lacksModel(props.role)}>
                <span class="muted">
                  {" · "}
                  {props.role.local?.model ??
                    (modelName(props.role.model ?? "") || text.modelDefault)}
                </span>
              </Show>
            </ClientName>
          </span>
          <span class="single-agent-idle-state">
            {strings.team.roster.live.waiting}
          </span>
        </div>
      </div>
      <SavedRoleStart
        controls={props.controls}
        role={props.role}
        open={props.open}
        launch={launch}
        hold={press.hold}
      />
    </div>
  );
}

export function AgentIdle(props: {
  controls: ProjectTerminalActions;
  open: boolean;
  client: Common_AccountClient;
  /** The client the person picked; `undefined`: nobody did. */
  picked: Common_AccountClient | undefined;
  selection?: StartSelection;
  onClient: (client: Common_AccountClient | undefined) => void;
  onTerminals?: () => void;
  compact?: boolean;
  draft: StartDraft;
}) {
  const formId = createUniqueId();
  /** What a press would start: a plan gives the client that nobody picked, and the model. */
  const pair = (): LaunchPair | undefined => {
    if (props.draft.local[0]()) return { client: "open_code2", model: null };
    if (!props.selection?.managed) return { client: props.client, model: null };
    const next = props.selection.preview?.next;
    if (next) return { client: next.client, model: next.model };
    return props.picked && { client: props.picked, model: null };
  };
  const [shown, setShown] = untrack(() => props.draft.opened);
  let box: HTMLDivElement | undefined;
  return (
    <div class="single-agent-idle" ref={(element) => (box = element)}>
      <div class="single-agent-row">
        <Show when={!props.compact}>
          <Show when={pair()}>
            {(start) => (
              <span class="role-tab-tile" aria-hidden="true">
                <ClientMark client={start().client} />
              </span>
            )}
          </Show>
          <div class="single-agent-row-who">
            <span class="single-agent-row-client">
              <Show when={pair()} fallback={text.clientByPlan}>
                {(start) => (
                  <>
                    <ClientName client={start().client}>
                      {strings.accounts.clients[start().client]}
                    </ClientName>
                    <Show when={props.draft.local[0]() || !lacksModel(start())}>
                      <span class="muted">
                        {" "}
                        ·{" "}
                        {props.draft.local[0]()
                          ? (props.draft.destination[0]()?.model ??
                            text.local.source)
                          : modelName(start().model ?? "") || text.modelDefault}
                      </span>
                    </Show>
                  </>
                )}
              </Show>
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
          // It only opens the form, but reads as the start itself (ADE-748).
          disabled={props.controls.elsewhere()}
          onClick={() => {
            const opening = !shown();
            // Closed, the form forgets what was chosen in it.
            if (opening) setShown(true);
            else props.draft.clear();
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
          defaultClient={props.client}
          pickedClient={props.picked}
          selection={props.selection}
          onClient={props.onClient}
          draft={props.draft}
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
  draft: HandDraft;
  onOpen: () => void;
}) {
  const live = strings.team.roster.live;
  const client = () => props.terminal.hand_session!.client!;
  /** The terminal and its session: another one is asked about anew. */
  const offered = createMemo(() =>
    JSON.stringify([
      props.terminal.id,
      props.terminal.generation,
      client(),
      props.terminal.hand_session?.session_id,
    ]),
  );
  const draft = untrack(() => props.draft);
  createEffect(offered, (now) => draft.offer(now));
  const pending = () => draft.pending(offered());
  const press = createPress();
  const adoptionCostId = createUniqueId();
  const adoptionAccount = () =>
    props.controls
      .accounts()
      ?.list()
      .find((account) => account.id === pending()?.account_id);
  const adoptionWarning = press.hold(() =>
    antigravityCloudWarning(adoptionAccount()),
  );
  const adoptionCost = press.hold(() =>
    adoptionWarning()
      ? undefined
      : accountCostHint(adoptionAccount(), "narrow-card"),
  );
  const adoptionTerms = () => [
    props.controls.projectId(),
    pending()?.resume,
    pending()?.client,
    launchChargeTerms(props.controls.accounts(), pending()?.account_id),
    confirmStop?.checked,
  ];
  const adoptionPress = createPointerPress(adoptionTerms);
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
      draft.adopt(offered(), defaults);
      if (defaults.resume) onSettled(() => confirmStop?.focus());
    },
  );
  const canAdopt = () =>
    !props.controls.roleTab() &&
    ["owner", "phone"].includes(
      props.controls.client()?.welcome.principal.kind ?? "",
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
                defaultClient={defaults().client}
                onTerminals={props.onOpen}
                draft={draft.form}
              />
            }
          >
            {(resume) => (
              <form
                class="core-form"
                onPointerDown={press.begin}
                onKeyDown={dropRepeatedEnter}
                onSubmit={(event) => {
                  event.preventDefault();
                  if (!new FormData(event.currentTarget).has("confirm_stop"))
                    return;
                  props.controls.mutateRole("agent.start", {
                    project_id: props.controls.projectId(),
                    role: { key: "agent", title: roleTitle("agent") },
                    client: defaults().client,
                    resume_from_session: { ...resume(), confirm_stop: true },
                  });
                }}
              >
                <p>
                  {resume().session_id
                    ? strings.team.global.adoptionHint
                    : strings.team.global.adoptionFreshHint(
                        strings.accounts.clients[defaults().client],
                      )}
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
                <Show when={adoptionWarning()}>
                  {(line) => <p class="role-launch-cost">{line()}</p>}
                </Show>
                <HooksQuestion live={options} />
                <div class="core-form-actions">
                  <button
                    type="submit"
                    class="primary"
                    disabled={props.controls.busy()}
                    aria-describedby={
                      adoptionCost() ? adoptionCostId : undefined
                    }
                    {...adoptionPress.submit}
                  >
                    {text.adopt}
                  </button>
                  <button
                    type="button"
                    class="quiet"
                    onClick={() => {
                      draft.clear();
                      onSettled(() => adoptButton?.focus());
                    }}
                  >
                    {strings.terminal.role.cancel}
                  </button>
                </div>
                <Show when={adoptionCost()}>
                  {(line) => (
                    <p id={adoptionCostId} class="role-launch-cost">
                      {line()}
                    </p>
                  )}
                </Show>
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
    // The core gives it to a team's role alone, so this page has no words for it.
    case "unread":
      return waitSentence(terminal, wait);
    case "limit_reset":
      if (refusedAgain(wait)) return text.waiting.limit_refused;
      return wait.by_room ? text.waiting.limit_room : text.waiting.limit_reset;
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
  onTerminal: (id: string) => void;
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
      <KeptNotes
        projectId={props.projectId}
        onTerminal={(_, id) => props.onTerminal(id)}
      />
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

/**
 * A limit window by its length: «5 ч», «неделя», «месяц». Claude's status line
 * leaves the length out, so there the vendor's name of the window tells it.
 */
function windowPeriod({
  name,
  window_minutes: minutes,
}: Common_AccountLimitWindow): string | undefined {
  const { periods } = strings.overview.limits;
  const day = 24 * 60;
  if (minutes === 300 || name === "five_hour") return periods.fiveHour;
  if (minutes === 7 * day || name.startsWith("seven_day")) return periods.week;
  return minutes !== null && minutes >= 28 * day && minutes <= 31 * day
    ? periods.month
    : undefined;
}

/**
 * When a window without a reset time has ended at the latest: its length after
 * the reading, as «Лимиты» counts it (usage.md 2.3). A Claude name without
 * minutes has the length of accounts.md 4.4. Null while no length is known.
 */
function lengthEnd(
  { name, window_minutes: minutes }: Common_AccountLimitWindow,
  readAt: string,
): number | null {
  const week = 7 * 24 * 60;
  const length =
    minutes ??
    (name === "five_hour"
      ? 300
      : name === "seven_day" || name.startsWith("seven_day_scoped.")
        ? week
        : null);
  return length === null ? null : Date.parse(readAt) + length * 60_000;
}

/** The period with the models it counts, where it is not all of them. */
function windowName(window: Common_AccountLimitWindow): string {
  const { name } = window;
  const period = windowPeriod(window);
  if (!period)
    return name === "spend_limit" || name === "quota"
      ? strings.usage.limits.names[name]
      : name;
  const models = window.model ?? windowGroup(name);
  return models ? `${period} (${models})` : period;
}

/** The bound account, or the core's selection for the next start. */
export function AgentLimits(props: {
  controls: ProjectTerminalActions;
  terminal?: Common_Terminal;
  selection?: StartSelection;
}) {
  const actions = props.controls.accounts;
  const away = useAway();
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
  const [now, setNow] = createSignal(Date.now());
  const timer = setInterval(() => setNow(Date.now()), 60_000);
  onCleanup(() => clearInterval(timer));
  /** The window as it stands: the numbers of one that has ended since are of the past. */
  const ring = (window: Common_AccountLimitWindow, readAt: string): Ring => {
    const words = strings.usage.limits;
    const name = windowName(window);
    const reset = window.resets_at;
    const end = reset ? Date.parse(reset) : lengthEnd(window, readAt);
    if (end !== null && end <= now())
      return {
        name,
        percent: null,
        reached: false,
        resetsAt: null,
        note: reset
          ? words.wasReset(reset)
          : words.ended(new Date(end).toISOString()),
        end: null,
      };
    return {
      name,
      percent: window.used_percent,
      reached: window.reached,
      resetsAt: reset,
      note: window.reached ? words.reached : null,
      end: reset
        ? strings.overview.limits.reset(strings.overview.when(reset))
        : null,
    };
  };
  const goesOn = () =>
    props.terminal &&
    goesOnLine(
      props.terminal,
      (id) =>
        actions()
          ?.list()
          .find((entry) => entry.id === id)?.label,
      now(),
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
          // ADE-648: no core, no accounts; the account itself is not the cause.
          away() ? (
            <NoData text={strings.usage.problems.offline} />
          ) : missing() === text.limitsLoading ? (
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
                <For
                  each={current().limits?.windows ?? []}
                  keyed={(window) => window.name}
                >
                  {(window) => {
                    const value = createMemo(() =>
                      ring(window(), current().limits?.read_at ?? ""),
                    );
                    return (
                      <li class="ov-agent-window">
                        <LimitRing
                          name={value().name}
                          percent={value().percent}
                          reached={value().reached}
                          resetsAt={value().resetsAt}
                          note={value().note}
                          end={value().end}
                          separateLabel
                        />
                      </li>
                    );
                  }}
                </For>
              </ul>
              <Show when={current().limits?.read_at}>
                {(read) => (
                  <p class="muted ov-agent-read">
                    {strings.usage.limits.readAt(read())}
                  </p>
                )}
              </Show>
            </Show>
            <Show when={goesOn()}>
              {(line) => <p class="ov-limit-moves">{line()}</p>}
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
  /** Where the client picked is kept outside the form, for the row it opened from. */
  onClient?: (client: Common_AccountClient | undefined) => void;
  pickedClient?: Common_AccountClient;
  /** The client while nobody picked one. A project with a plan starts the plan's instead. */
  defaultClient?: Common_AccountClient;
  selection?: StartSelection;
  /** The form's id, for the button that opens it. */
  id?: string;
  /**
   * The form is closed (ADE-73, the single agent's row); what blocks the
   * start still shows under the row.
   */
  collapsed?: boolean;
  /** Kept by the page around the form; without it the choices go with the form. */
  draft?: StartDraft;
}) {
  const draft = untrack(() => props.draft) ?? createStartDraft();
  const [ownPick, setOwnPick] = createClientPick(
    () => props.controls.savedChoice("agent"),
    draft.client,
  );
  /** ADE-620: the client the person picked. Without a pick a plan gives the client. */
  const pickedClient = () => (props.onClient ? props.pickedClient : ownPick());
  const ownClient = () =>
    pickedClient() ?? props.defaultClient ?? "claude_code";
  /** The person went back to the plan, which picks for a new session only. */
  const [planAsked, setPlanAsked] = draft.planAsked;
  const [local, setLocal] = draft.local;
  const [destination, setDestination] = draft.destination;
  /** The system whose server field on the screen now had its check answered. */
  const [checked, setChecked] = createSignal<object>();
  const press = createPress();
  const past = createPastSessions(
    props.controls,
    () =>
      props.open && !props.collapsed && !local() ? ownClient() : undefined,
    press.hold,
    planAsked,
    draft.session,
  );
  /** Read here where the page around the form does not show the selection itself. */
  const ownSelection =
    "selection" in props
      ? undefined
      : createSingleStartSelection(
          props.controls,
          ownClient,
          () => props.open && !props.collapsed,
          pickedClient,
        );
  const selection = () => props.selection ?? ownSelection?.();
  const [managed, setManaged] = draft.managed;
  const [folder, setFolder] = draft.folder;
  const [sandbox, setSandbox] = draft.sandbox;
  const mode = () => sandbox() ?? props.controls.savedSandbox("agent");
  const [language, setLanguage] = draft.language;
  const [permission, setPermission] = draft.permission;
  const saved = () => props.controls.savedProfile("agent", startClient());
  const linkedFolder = () => {
    const source = past.selected();
    const id = source ? source.worktree_id : folder()?.id;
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
    clientStays: createUniqueId(),
    account: createUniqueId(),
    planPick: createUniqueId(),
    charged: createUniqueId(),
    folder: createUniqueId(),
    goneAccount: createUniqueId(),
    goneFolder: createUniqueId(),
    warning: createUniqueId(),
    launchCost: createUniqueId(),
    chooseLaunchAccount: createUniqueId(),
    reason: createUniqueId(),
  };
  const choice = createClientChoice(
    props.controls.accounts,
    () => props.open && !props.collapsed,
    true,
  );
  /** Only what the server field on the screen has checked can start. */
  const unchecked = () =>
    !destination() || !choice.local() || checked() !== choice.local();
  /** The form came back with a destination, which is checked anew. */
  const [cameBack, setCameBack] = createSignal(
    untrack(() => Boolean(destination())),
  );
  // One that stays mounted while its tab is away comes back as one mounted anew does.
  createEffect(
    () => !(props.open && !props.collapsed) && Boolean(destination()),
    (left) => {
      if (left) setCameBack(true);
    },
  );
  /** Why the start of such a form is greyed; nothing before the system has answered. */
  const serverWhy = () => {
    if (!local() || !cameBack() || !unchecked() || choice.localPending())
      return undefined;
    return destination() && choice.local()
      ? text.local.recheck(text.local.check)
      : text.local.selection;
  };
  const starts = createStarts(
    props.controls.accounts,
    props.controls.projectId,
    choice.open,
    () => props.open && !local() && !selection()?.managed,
  );
  const resolved = () =>
    starts.starts()?.find((entry) => entry.client === client())?.start;
  const [asked, setAsked] = createSignal(0);
  const { mode: planMode, atLimit } = usePlanRead({
    actions: props.controls.accounts,
    projectId: props.controls.projectId,
    asked,
  });
  /** The core has not named the account yet, so the form starts nothing. */
  const naming = () =>
    !local() &&
    (planMode() === "loading" ||
      (planMode() === "managed" && selection() === undefined));
  /**
   * The selection reads the plan apart from the mode, so it decides where the mode's own read
   * failed.
   */
  const planned = () =>
    planMode() === "managed" ||
    (planMode() === "unknown" && Boolean(selection()?.managed));
  /** ADE-485: the plan's account; the core's answer to the last press is the newer one. */
  const plannedAccount = () =>
    selection()?.managed
      ? (changedOn(
          pickedClient(),
          props.controls.operationError(),
          props.controls.attemptedLaunch(),
        ) ?? selection()?.id)
      : undefined;
  // The press sends the account the form showed; the core refuses a changed one.
  const shownPlanned = press.hold(plannedAccount);
  const planGivesClient = () => planned() && !pickedClient();
  /** The client that a start from here keeps for the agent. */
  const stays = () =>
    planned() && !past.selected() ? pickedClient() : undefined;
  /** The client field stands on «По плану». */
  const onPlan = () => planGivesClient() && !past.selected() && !account();
  const clientLine = () => clientAtLimit(atLimit(), stays(), onPlan());
  /** Whose accounts the field offers. */
  const accountClients = () =>
    planGivesClient() ? choice.open() : [ownClient()];
  const accounts = () =>
    accountsOf(props.controls.accounts()?.list(), accountClients());
  const [ownAccount, setOwnAccount] = draft.account;
  /** The account picked by name, of those the field offers. */
  const pickedAccount = () =>
    accounts().find((entry) => entry.id === ownAccount()?.id);
  const unoffered = () =>
    local() || past.selected()
      ? undefined
      : goneAccount(ownAccount(), props.controls.accounts()?.list(), {
          // The plan and the client chosen before are read anew on a connection.
          known:
            planMode() !== "loading" &&
            (planMode() !== "unknown" || selection() !== undefined) &&
            props.controls.savedChoice("agent") !== undefined,
          clients: accountClients(),
          byPlan: planGivesClient(),
        });
  const goneFolder = () =>
    past.selected()
      ? undefined
      : goneChoice(
          folder(),
          props.controls.client() && props.controls.worktrees(),
        );
  const gone = () =>
    Boolean(unoffered() || goneFolder() || (!local() && past.lost()));
  const account = () => pickedAccount()?.id ?? "";
  createEarlyChargeCheck(props.controls.accounts, () => {
    if (!props.open || props.collapsed || local() || past.selected()) return;
    const id = account();
    if (id) return [id];
    const preview = selection()?.preview;
    return preview ? previewChargeAccounts(preview) : [];
  });
  const chargesToCheck = press.hold(() =>
    !local() && !past.selected() && planned() && !account()
      ? pressChargeAccount(
          selection()?.preview,
          props.controls.accounts()?.list(),
          pickedClient(),
        )
      : undefined,
  );
  /** The client of the form's own fields: an account picked by name brings its client. */
  const client = () =>
    (past.selected() ? undefined : pickedAccount()?.client) ?? ownClient();
  const unnamed = createUnnamedPress(
    () =>
      planMode() !== "none" &&
      !past.selected() &&
      !account() &&
      !plannedAccount() &&
      !chargesToCheck(),
  );
  /** Only the person starts on these accounts, so the field asks for one. */
  const charged = press.hold(() =>
    !local() && !past.selected() && !account() && !plannedAccount()
      ? chargedHint(selection()?.preview)
      : undefined,
  );
  const unnamedWhy = press.hold(() =>
    unnamed.waiting() && !naming()
      ? charged()
        ? strings.accounts.extraCharges.unchosen
        : unnamedReason(selection()?.preview, pickedClient())
      : undefined,
  );
  /** On the plan's item the plan sets the model, the effort and a client that nobody picked. */
  const byPlan = press.hold(
    () => !local() && planned() && !past.selected() && !account(),
  );
  /** The client a press starts, which the rest of the form follows. */
  const startClient = press.hold(() =>
    local()
      ? "open_code2"
      : pickedClient() ||
        (byPlan() &&
          planClient(
            selection()?.preview?.next,
            plannedAccount(),
            props.controls.accounts()?.list(),
          )) ||
        chargesToCheck()?.client ||
        client(),
  );
  const needsDefault = () => !local() && !past.selected() && !account();
  const legacyRequest = () =>
    props.open && !props.collapsed && needsDefault() && planMode() === "none"
      ? { client: startClient(), project_id: props.controls.projectId() }
      : undefined;
  const launchCheck = createStartAccountCheck(
    props.controls.accounts,
    legacyRequest,
  );
  const namedDefault = press.hold(() => {
    const checked = launchCheck.resolution()?.account;
    if (checked)
      return { id: checked.id, label: checked.label, account: checked };
    const start = resolved();
    if (start?.kind !== "account" || !start.accountId) return undefined;
    const account = props.controls
      .accounts()
      ?.list()
      .find((row) => row.id === start.accountId);
    return { id: start.accountId, label: start.label, account };
  });
  const shownDefault = () =>
    needsDefault() && !planned() ? namedDefault() : undefined;
  const checkingLaunchAccount = () => !shownDefault() && launchCheck.waiting();
  const chooseLaunchAccount = () => !shownDefault() && launchCheck.choose();
  // ADE-550: what «Как у клиента» means for the start that a press would make.
  const clientPrompts = press.hold(
    createClientPrompts({
      client: props.controls.client,
      args: () => {
        if (!props.open || props.collapsed || naming() || local())
          return undefined;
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
  const named = createNamedModel(client, undefined, draft.named);
  const limitNow = createMinuteClock(
    () => props.open && !local() && !past.selected(),
  );
  const options = heldModelOptions(
    createModelOptions(props.controls.accounts, () =>
      props.open && !props.collapsed && !local() && ownClient()
        ? {
            ...(byPlan() && shownPlanned()
              ? {
                  client: startClient(),
                  account_id: shownPlanned(),
                }
              : {
                  client: client(),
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
          pickedClient(),
        )
      : undefined,
  );
  const launchOrder = () => {
    if (selection()?.managed) {
      const nameOf = (id: string) => accountName(props.controls.accounts(), id);
      const id = plannedAccount();
      return id
        ? strings.core.launchAccount.byPlan(nameOf(id))
        : planItem(selection()?.preview, nameOf, pickedClient());
    }
    const order = namedDefault();
    return order ? text.launchOrderAccount(order.label) : text.launchOrder;
  };
  const startAccountId = () => {
    if (local()) return;
    const resume = past.resume();
    return resume
      ? (past.destination() ?? resume.account_id)
      : account() ||
          shownPlanned() ||
          chargesToCheck()?.id ||
          shownDefault()?.id;
  };
  const launchCost = press.hold(() => {
    if (local() || past.resume()?.client === "codex") return;
    const id = startAccountId();
    const resolved = shownDefault()?.account;
    const row =
      props.controls
        .accounts()
        ?.list()
        .find((row) => row.id === id) ??
      (resolved?.id === id ? resolved : undefined);
    const cloud = antigravityCloudWarning(row);
    if (cloud) return { line: cloud, above: true };
    const legacy = !past.selected() && planMode() === "none";
    if (legacy && !row)
      return { line: strings.core.launchAccount.maybePaidStart, above: true };
    const line = accountCostHint(row, legacy ? undefined : "narrow-card");
    if (line) return { line, above: false };
  });
  const shownNextModel = press.hold(() => selection()?.preview?.next?.model);
  const startTerms = () => {
    const resume = local() ? undefined : past.resume();
    const destinationId = resume ? past.destination() : undefined;
    const expected =
      local() || resume || account() ? undefined : shownPlanned();
    const id = startAccountId();
    return {
      expected,
      terms: [
        props.controls.projectId(),
        Boolean(legacyRequest()),
        resume,
        destinationId,
        id,
        launchChargeTerms(props.controls.accounts(), id),
        launchCost()?.line,
        startClient(),
        local() ? destination() : undefined,
        byPlan() ? shownNextModel() : named.model(),
        byPlan() ? undefined : named.effort(),
        folder()?.id,
        mode(),
      ],
    };
  };
  const startPress = createPointerPress(
    startTerms,
    () => press.live(startTerms),
    ({ expected }) => expected,
  );
  const launchOrderHint = () => {
    if (selection()?.managed) {
      const preview = selection()?.preview;
      return plannedAccount() === preview?.next?.account_id
        ? previewAccountHint(preview, accounts(), limitNow())
        : undefined;
    }
    const start = resolved();
    if (start?.kind !== "account" || !start.accountId) return undefined;
    const next = accounts().find(({ id }) => id === start.accountId);
    return next && previewLimitLeft(next, named.model(), limitNow());
  };
  /** What stops the default start before the core is asked. */
  const blocked = () => {
    if (local() || selection()?.managed) return undefined;
    const start = resolved();
    if (start?.kind === "notInstalled") {
      if (client() === "claude_code" && managed())
        return !past.selected() && accounts().length === 0
          ? text.noAccount
          : undefined;
      return text.notInstalled;
    }
    if (!past.selected() && start?.kind === "none" && accounts().length === 0)
      return text.noAccount;
    return undefined;
  };
  const busy = () => props.controls.busy();
  const chargeProgress = createChargeProgress(
    busy,
    props.controls.trackChargeCheck,
  );
  const chargeHint = () =>
    byPlan() && !busy() ? chargeCheckHint(selection()?.preview) : undefined;
  /**
   * Keep a past-session answer or an extra-charge check on the form before opening the terminal.
   */
  const [stayForAnswer, setStayForAnswer] = createSignal(false);
  const refusal = () =>
    stayForAnswer() ? props.controls.startRefusal("agent") : undefined;
  const answer = createAnswerView(refusal, () =>
    props.controls.action.running(),
  );

  return (
    <>
      <form
        id={props.id}
        class="core-form single-agent-start"
        hidden={props.collapsed}
        aria-labelledby={ids.title}
        aria-describedby={ids.lead}
        onPointerDown={press.begin}
        onKeyDown={dropRepeatedEnter}
        onSubmit={(event) => {
          event.preventDefault();
          if (
            (local() ? unchecked() : past.loading()) ||
            busy() ||
            blocked() ||
            sandboxBlocked() ||
            gone() ||
            naming()
          )
            return;
          const values = new FormData(event.currentTarget);
          const resume = local() ? undefined : past.resume();
          const account = resume
            ? past.destination()
            : String(values.get("account") ?? "");
          const model = String(values.get("model") ?? "").trim();
          const effort = String(values.get("effort") ?? "");
          const folder = String(values.get("folder") ?? "");
          const selected = startClient();
          const expected =
            shownPlanned() ??
            (legacyRequest() ? shownDefault()?.id : undefined);
          if (legacyRequest() && !expected) {
            if (!chooseLaunchAccount()) launchCheck.check();
            return;
          }
          // The plan may give an account by now, with a client nobody saw: this press only asks.
          if (
            !local() &&
            !resume &&
            !account &&
            planMode() !== "none" &&
            !expected &&
            !chargesToCheck()
          ) {
            setAsked((times) => times + 1);
            selection()?.again();
            unnamed.made();
            return;
          }
          const checksCharges = Boolean(chargesToCheck());
          setStayForAnswer(
            Boolean((resume || checksCharges) && props.onStarted),
          );
          chargeProgress.begin(checksCharges);
          props.controls.mutateRole(
            "agent.start",
            {
              project_id: props.controls.projectId(),
              role: { key: "agent", title: singleTitle(selected) },
              client: selected,
              ...(!local() && pickedClient() && !resume && planMode() !== "none"
                ? { client_chosen: true }
                : {}),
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
              ...(local()
                ? { local: destination() }
                : account
                  ? { account_id: account }
                  : !resume && expected
                    ? { expect_account_id: expected }
                    : {}),
              ...(model ? { model } : {}),
              ...(effort ? { effort } : {}),
            },
            resume || checksCharges ? props.onStarted : undefined,
            resume ? past.refresh : undefined,
          );
          if (!resume && !checksCharges) props.onStarted?.();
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
        <div class="single-agent-fields role-fields">
          {/* The way out stands there before the system answers, too. */}
          <Show when={local() || choice.local() || choice.localPending()}>
            <SettingsSwitch
              class={
                local() || choice.local()
                  ? "role-model-server"
                  : "role-model-server local-pending"
              }
              label={text.local.source}
              checked={local()}
              disabled={busy()}
              onChange={(enabled) => {
                setDestination(undefined);
                setCameBack(false);
                setLocal(enabled);
                if (enabled) past.setFresh(true);
              }}
            />
          </Show>
          <Show when={local() && choice.local()}>
            {(support) => (
              <LocalServerField
                support={support()}
                initial={untrack(destination)}
                client={props.controls.client}
                busy={busy()}
                change={(next) => {
                  setDestination(next);
                  setChecked(next ? choice.local() : undefined);
                }}
              />
            )}
          </Show>
          <Show when={!local()}>
            <RoleFieldRow>
              <div class="single-agent-field">
                <label for={ids.client}>{text.client}</label>
                <div class="client-select">
                  <Dropdown
                    id={ids.client}
                    label={text.client}
                    describedBy={clientLine() ? ids.clientStays : undefined}
                    name="client"
                    value={onPlan() ? "" : client()}
                    disabled={busy()}
                    options={[
                      ...(planned()
                        ? [{ value: "" as const, label: text.clientByPlan }]
                        : []),
                      ...choice.options(client()),
                    ]}
                    onChange={(value) => {
                      const pick = value || undefined;
                      setOwnAccount(undefined);
                      draft.named[1](undefined);
                      if (props.onClient) props.onClient(pick);
                      else setOwnPick(pick);
                      setPlanAsked(!pick);
                      if (!pick) past.setFresh(true);
                      unnamed.forget();
                    }}
                  />
                </div>
              </div>
              <ClientStays id={ids.clientStays} line={clientLine()} />
              <Show when={ownClient() && !past.selected()}>
                <div class="single-agent-field">
                  <label for={ids.account}>{text.account}</label>
                  <Dropdown
                    id={ids.account}
                    class="start-account"
                    fullValueTitle
                    showSelectedDescription
                    describeSelectedOption={(id) =>
                      !id ||
                      describeAccountLimit(
                        pickedAccount(),
                        { client: client(), model: named.model() },
                        limitNow(),
                      )
                    }
                    label={text.account}
                    describedBy={
                      chooseLaunchAccount()
                        ? ids.chooseLaunchAccount
                        : unoffered()?.why
                          ? ids.goneAccount
                          : !unoffered() && planLine()
                            ? ids.planPick
                            : charged()
                              ? ids.charged
                              : undefined
                    }
                    name="account"
                    value={unoffered()?.id ?? account()}
                    disabled={busy()}
                    options={[
                      {
                        value: "",
                        label: launchOrder(),
                        ...limitDetails(launchOrderHint()),
                        disabled: !!charged(),
                      },
                      ...accountOptions(
                        accounts(),
                        planGivesClient(),
                        { client: client(), model: named.model() },
                        limitNow(),
                      ),
                      ...goneOption(unoffered()),
                    ]}
                    onChange={(id) =>
                      setOwnAccount(accountChoice(accounts(), id))
                    }
                  />
                  <Show when={unoffered()?.why}>
                    {(why) => (
                      <small id={ids.goneAccount} class="handover-why">
                        {why()}
                      </small>
                    )}
                  </Show>
                  <Show when={!unoffered() && planLine()}>
                    {(line) => (
                      <small id={ids.planPick} class="handover-why">
                        {line()}
                      </small>
                    )}
                  </Show>
                  <Show when={charged()}>
                    {(line) => (
                      <small id={ids.charged} class="handover-why">
                        {line()}
                      </small>
                    )}
                  </Show>
                </div>
              </Show>
            </RoleFieldRow>
            <Show when={ownClient()} keyed>
              {(_anew) => {
                return (
                  <RoleFieldRow>
                    <ModelPicker
                      roleLayout
                      launchOrder={
                        !past.selected() &&
                        usesAccountLaunchOrder(accounts(), {
                          mode: planMode(),
                          account: unoffered()?.id ?? account(),
                        })
                      }
                      live={options}
                      model={named.model()}
                      effort={named.effort()}
                      onModel={named.setModel}
                      onEffort={named.setEffort}
                      modelName="model"
                      effortName="effort"
                      disabled={busy()}
                      planned={byPlan()}
                    />
                  </RoleFieldRow>
                );
              }}
            </Show>
            <HooksQuestion live={options} />
          </Show>
          <RoleFieldRow class="role-profile-row worktree-sandbox-row">
            <WorktreeSandboxField
              value={mode()}
              capability={props.controls.worktreeSandbox()}
              busy={busy()}
              linked={linked()}
              fixedCheckout={Boolean(past.selected())}
              change={setSandbox}
            />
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
          </RoleFieldRow>
          <Show when={!past.selected()}>
            {/* The worktrees arrive on their own; the field waits for them
                alone. */}
            <Loading fallback={null}>
              <div class="single-agent-field role-checkout-field">
                <label for={ids.folder}>{strings.terminal.checkout}</label>
                <Dropdown
                  id={ids.folder}
                  label={strings.terminal.checkout}
                  describedBy={goneFolder() ? ids.goneFolder : undefined}
                  name="folder"
                  value={folder()?.id ?? ""}
                  disabled={busy()}
                  options={[
                    { value: "", label: strings.terminal.mainCheckout },
                    ...props.controls.worktrees().map((worktree) => ({
                      value: worktree.id,
                      label: worktree.path,
                    })),
                    ...goneOption(goneFolder()),
                  ]}
                  onChange={(id) =>
                    setFolder(folderChoice(props.controls.worktrees(), id))
                  }
                />
                <Show when={goneFolder()}>
                  <small id={ids.goneFolder} class="handover-why">
                    {strings.team.task.folderDeleted}
                  </small>
                </Show>
              </div>
            </Loading>
          </Show>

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
        <Show when={!local()}>
          <PastSessions picker={past} disabled={busy()} />
        </Show>
        <Show when={launchCost()?.above && launchCost()?.line}>
          {(line) => (
            <p id={ids.launchCost} class="role-launch-cost">
              {line()}
            </p>
          )}
        </Show>
        <ChooseLaunchAccount
          id={ids.chooseLaunchAccount}
          fieldId={ids.account}
          show={chooseLaunchAccount()}
          advice={launchCheck.advice()}
        />
        <div class="core-form-actions">
          <button
            type="submit"
            class="primary"
            {...startPress.submit}
            disabled={
              busy() ||
              Boolean(blocked()) ||
              sandboxBlocked() ||
              gone() ||
              checkingLaunchAccount() ||
              chooseLaunchAccount() ||
              (local() && unchecked())
            }
            aria-disabled={
              (!local() && past.loading()) || naming() ? "true" : undefined
            }
            aria-busy={
              (!local() && past.loading()) || naming() ? "true" : undefined
            }
            aria-describedby={
              [
                blocked() || unnamedWhy() || serverWhy()
                  ? ids.reason
                  : undefined,
                launchCost() ? ids.launchCost : undefined,
                chooseLaunchAccount() ? ids.chooseLaunchAccount : undefined,
              ]
                .filter(Boolean)
                .join(" ") || undefined
            }
          >
            <ClientMark client={startClient()} />
            {chargeProgress.active()
              ? strings.core.launchAccount.checkingCharges
              : checkingLaunchAccount()
                ? strings.accounts.plan.checking
                : !local() && (past.selected() || past.lost())
                  ? strings.terminal.past.submit
                  : startClient() === "codex"
                    ? strings.shell.palette.actions.launchCodex
                    : startClient() === "claude_code"
                      ? text.start
                      : text.startClient(
                          strings.accounts.clients[startClient()],
                        )}
          </button>
        </div>
        <Show when={refusal()}>
          {(error) => (
            <div class="press-answer" ref={answer.place}>
              <Show
                when={props.controls.managedLaunchFor()}
                fallback={
                  <StartError
                    controls={props.controls}
                    error={error()}
                    texts={adoptionText}
                  />
                }
              >
                <ManagedLaunchNotice controls={props.controls} />
              </Show>
            </div>
          )}
        </Show>
        <Show when={!local() && !props.collapsed && !blocked() && unnamedWhy()}>
          {(why) => (
            <PressNote id={ids.reason} presses={asked()}>
              {why()}
            </PressNote>
          )}
        </Show>
        <Show when={!launchCost()?.above && launchCost()?.line}>
          {(line) => (
            <p id={ids.launchCost} class="role-launch-cost">
              {line()}
            </p>
          )}
        </Show>
        <Show when={chargeHint()}>
          {(line) => <p class="muted">{line()}</p>}
        </Show>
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
      <Show when={!props.collapsed && serverWhy()}>
        {(why) => (
          <p id={ids.reason} class="muted">
            {why()}
          </p>
        )}
      </Show>
    </>
  );
}
