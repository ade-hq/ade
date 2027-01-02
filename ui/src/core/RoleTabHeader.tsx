import { RefusedStartRows } from "./RefusedStartRows";
import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  untrack,
} from "solid-js";
import { Portal, type JSX } from "@solidjs/web";
import { RestartIcon, SwapIcon } from "../team/icons";
import { createMinuteClock, createStopClock, holderMark } from "../team/stop";
import { backgroundWords } from "./background";
import { useControlActions } from "./ApprovalRows";
import { settingText } from "./settings-registry";
import { useConsentRoute } from "../actions/consent-route";
import { ReadWaitingMailButton, type MailProgress } from "./ReadWaitingMail";
import {
  canAskAboutFullLimit,
  supportsFullLimit,
} from "./FullLimitConfirmation";
import {
  AccountPlanStatus,
  roleTitle,
  useRoleAccountPlan,
} from "../accounts/AccountPlanStatus";
import {
  commandWaitLine,
  limitOverLine,
  nextGateReset,
  roleGateLine,
  type RoleGate,
} from "../accounts/gates";
import { accountLimitWindows, windowLabel } from "../accounts/limit-left";
import { unmeasured } from "../accounts/unmeasured";
import { effortLabel } from "../clients/ModelPicker";
import { ClientMark, ClientName } from "../clients/ClientMark";
import { CoreError } from "../ipc/client";
import { ExtraChargesDialog } from "../accounts/ExtraCharges";
import {
  canCheckUnknownCharges,
  formatMoveQuota,
  moveChargeCheck,
} from "../accounts/extra-charges";
import { useChargeNotice } from "../accounts/ChargeNoticeScope";
import { accountRemainingPercent } from "../accounts/limit-left";
import { modelIdAttributes, modelName } from "../clients/model-name";
import { clientNames } from "../terminal/agents";
import { sameStamp } from "../data/kept";
import type { Args, Result } from "../ipc/wire";
import type {
  Common_Account,
  Common_PaidElsewhere,
  Common_RoleRecovery,
  Common_Terminal,
} from "../ipc/wire.generated";
import { createPageRead, type PageRead } from "../data/page-read";
import { notConnected } from "../data/start-reason";
import { awaitsFirstMessage } from "../data/projects-source";
import { Dropdown } from "../shell/Dropdown";
import {
  ChatIcon,
  InfoIcon,
  TerminalIcon,
  GearIcon,
  MemoryIcon,
  MoreIcon,
  PlusIcon,
  ShieldIcon,
  TrashIcon,
  PlayIcon,
  StopIcon,
} from "../shell/icons";
import { aboveKeyboard } from "../shell/keyboard";
import { growAbove, MoreMenu, placeUnder } from "../shell/MoreMenu";
import { createMedia, PHONE_QUERY } from "../shell/phone";
import {
  createPress,
  requireFreshEnter,
  trackBlurredPress,
} from "../shell/press";
import {
  createChargeProgress,
  namedPressChargeAccount,
  pressChargeAccount,
} from "./launch-charge-check";
import {
  LaunchNotice,
  RoleCompactionForm,
  RoleControlLine,
  RoleSetOptions,
  unverifiedLaunch,
  useRoleCompaction,
  useRoleControl,
  useRoleRecovery,
  useRoleSets,
} from "./RoleControl";
import { RecoveryForm, nobodyReturns } from "./RoleRecovery";
import { handedIn, handedInTitle } from "./handed-in";
import { endsWithReset } from "./holds";
import { hookStatus } from "./hook-status";
import { modelChangeText } from "./opencode-model";
import { rereadNotice } from "./reread-notice";
import {
  HookStatusLine,
  explainsLaunch,
  hookReportDue,
  problemText,
} from "./HookStatusLine";
import { followInApp } from "../shell/section-list";
import { LettersHeldLine } from "./LettersHeldLine";
import { WARNING_STANDS_MS } from "./letters-held";
import { hasOpenDecision, waitsForDecision } from "./waits-for-decision";
import { strings } from "../strings";
import { quotaRemaining } from "../i18n/quota";
import {
  payerUnknown,
  heldDispatchWait,
  letterLine,
  letterWait,
  undatedTabLine,
  refusedAgain,
  restartObstacle,
  undatedLimitWait,
} from "../waiting/agent-wait";
import { RestoreTabNote, restoreResetTime } from "./RestoreSummary";
import { DeafMark, useDeafFor } from "./DeafMark";
import { followMove } from "./move-follow";
import {
  atMoveLimit,
  blockedByHold,
  moveNoticeText,
  moveErrorText,
  moveSessionBlock,
  moveSessionFileReason,
  moveSkipText,
  moveStepText,
  moveTargets as targetsOf,
  noticeSkips,
  ownMoveSpeaks,
  refusedForBilling,
  returnedForBilling,
  returnDelayText,
} from "./moves";
import {
  handoverErrorText,
  replacementLabel,
  runningLine,
  unfinished,
} from "./handover";
import {
  accountCostHint,
  accountName,
  changedAccount,
  conversationPayerWarning,
  createLaunchPreview,
  launchCostAccount,
  launchLine,
  newSessionPair,
  refusedBeforePress,
  saysNoRoom,
  shownAccount,
  shownArgs,
  type LaunchSession,
} from "./launch-account";
import {
  createLegacyResolution,
  describeResolution,
  hasBinding,
  liveResolution,
  resolutionCostAccount,
  resolutionLine,
  type ResolveLaunch,
  type ShownResolution,
} from "./legacy-launch";
import {
  clientPromptsLine,
  createClientPrompts,
  longestClientPromptsLine,
} from "./client-prompts";
import { rosterModel } from "./roster-model";
import { StartError } from "./StartError";
import {
  AnswerLanguageField,
  PermissionField,
  RoleClientField,
  RoleProfileFields,
  WorktreeSandboxField,
} from "./RoleControl";
import {
  languageName,
  savedLanguageNote,
  shownLanguage,
  speaksWithOwner,
} from "./answer-language";
import {
  permissionName,
  profilePatch,
  savedPermissionNote,
  shownPermission,
  permissionMark,
  runningTrustNote,
} from "./role-permission";
import { sandboxReason } from "./errors";
import { HandoverPanel, type HandoverSubmit } from "./HandoverPanel";
import { HandoverStatus } from "./HandoverStatus";
import { RolePlaceGroup, type RolePlaces } from "./RolePlace";
import { createAnswerView, LiftHoldLink, type AnswerView } from "./parts";
import {
  adehqReturns,
  comesBack,
  comesBackLabel,
  comesBackNote,
  freshRecoveryNote,
} from "./comes-back";
import type { RoleTask } from "./CoreRoster";
import { onlyPm } from "./sent-role";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import { expectArrival, focusQuietly } from "../actions/arrival";
import { roleHosts, type RoleHost } from "../actions/hosts";
import type { ActionState } from "../actions/types";
import { dialogueModeLabel, dialogueModes } from "../dialogue/mode-switch";
import { isRendered } from "../format";
import { lateFor, useNotice } from "../shell/notice";

const text = strings.terminal.role;

const PAYER_REPLY_MS = 5_000;

/**
 * A refusal can open a dialog, which stands inside the form in the document: Escape there closes
 * the dialog alone, and Enter in a field of it does not send the form.
 */
const keepInDialog = (event: KeyboardEvent) => {
  const { target } = event;
  if (!(target instanceof Element && target.closest("dialog"))) return;
  event.stopPropagation();
  if (event.key === "Enter" && target instanceof HTMLInputElement)
    event.preventDefault();
};

/** The role and generation an action is meant for (adapters.md 8). */
type RoleTarget = { role_id: string; expect_generation: number };

const waitsForKey = (terminal: Common_Terminal) =>
  terminal.state === "running" &&
  !hasOpenDecision(terminal) &&
  !!terminal.key_route_refusal;

/**
 * What every place that names a role's state shows (adapters.md 6.1): what
 * adehq does about a stopped agent (recovery.md), a lost tab, a limit that has
 * reset while the agent stands and a resumed session that did not go on
 * (waiting.md), a decision of the person that it waits for, work that goes on
 * in the background, a confirmed idle session
 * as «Свободен», otherwise the agent's display state. With `now` a background
 * command has its minutes.
 */
export function roleStateLabel(
  terminal: Common_Terminal,
  recovery?: Common_RoleRecovery,
  now?: number,
): string {
  if (terminal.key_sign_in_refusal) {
    if (terminal.state === "lost") return text.lost;
    if (terminal.state === "exited") return text.state.ended;
    if (hasOpenDecision(terminal)) return text.state.waiting_approval;
    if (waitsForDecision(terminal)) return text.waitsForDecision;
  }
  if (waitsForKey(terminal)) return text.keyRouteWaiting;
  const agent = terminal.agent;
  const back = comesBack(terminal, recovery);
  const label = back && comesBackLabel(back);
  if (label) return label;
  if (terminal.state === "lost") return text.lost;
  if (!agent) return text.state.unknown;
  const hand = handedIn(terminal, recovery);
  if (hand) return handedInTitle(hand);
  if (terminal.waits?.reason === "limit_reset") {
    if (refusedAgain(terminal.waits)) return text.limitRefused;
    return terminal.waits.by_room ? text.limitHasRoom : text.limitWasReset;
  }
  // It stands with its work open, so it is not free.
  if (terminal.waits?.reason === "resumed_idle")
    return strings.terminal.single.waiting.resumed_idle;
  if (awaitsFirstMessage(terminal)) return text.firstMessage;
  if (waitsForDecision(terminal)) return text.waitsForDecision;
  // Claude Code confirms idle beside a running command, too.
  if (terminal.background) return backgroundWords(terminal.background, now);
  if (agent.state === "waiting_input" && agent.idle_confirmed_at)
    return text.idle;
  return text.state[agent.state];
}

/** The generation's recorded tokens, 0 before its first record. */
function usageTotal(terminal: Common_Terminal): number {
  const usage = terminal.agent?.usage;
  return usage
    ? usage.input_tokens +
        usage.output_tokens +
        usage.cache_read_tokens +
        usage.cache_write_tokens
    : 0;
}

export function accountLimitLabel(
  account: Common_Account | undefined,
  now: number,
  withPeriod = false,
  model = "",
) {
  const current = accountLimitWindows(account, model).filter(
    (window) => !window.resets_at || Date.parse(window.resets_at) > now,
  );
  if (current.some((window) => window.reached)) return text.limitReached;
  const highest = current.reduce<(typeof current)[number] | undefined>(
    (best, window) =>
      (window.used_percent ?? -Infinity) > (best?.used_percent ?? -Infinity)
        ? window
        : best,
    undefined,
  );
  if (highest?.used_percent == null) return undefined;
  const remaining = quotaRemaining(highest.used_percent);
  if (remaining === 0) return text.limitReached;
  const left = strings.quota.left(remaining);
  return withPeriod ? `${windowLabel(highest)}: ${left}` : left;
}

export function TerminalDialogueButton(props: {
  open: () => void;
  back?: boolean;
}) {
  const label = () =>
    props.back ? strings.terminal.dialogue.terminalView : text.dialog;
  const currentView = () =>
    props.back === undefined
      ? undefined
      : props.back
        ? strings.terminal.dialogue.dialogueView
        : strings.terminal.dialogue.terminalView;
  return (
    <button
      type="button"
      class="role-tab-dialog"
      title={label()}
      aria-label={label()}
      aria-description={currentView()}
      data-dialogue={props.back ? "" : undefined}
      onClick={() => props.open()}
    >
      <Show when={props.back} fallback={<ChatIcon />}>
        <TerminalIcon />
      </Show>
      <span class="role-tab-dialog-label">{label()}</span>
    </button>
  );
}

/** ADE-266 (PM 12:04 b): the short cause of a package failure the core names. */
const failureCauses: Readonly<
  Record<string, keyof typeof strings.terminal.dialogue.composer.fetchCause>
> = {
  download: "network",
  disk_shortage: "disk",
  storage: "storage",
  digest_mismatch: "check",
  invalid_archive: "check",
  busy: "busy",
  process: "start",
  readiness: "start",
};

function fetchFailedText(failure: string | undefined) {
  const composer = strings.terminal.dialogue.composer;
  const cause = failure ? failureCauses[failure] : undefined;
  return cause
    ? composer.fetchFailedBecause(composer.fetchCause[cause])
    : composer.fetchFailed;
}

export function ManagedLaunchNotice(props: {
  controls: ProjectTerminalActions;
  terminal?: Common_Terminal;
  roster?: true;
  /** Brings the refusal into view; its buttons ask again. */
  answer?: AnswerView;
}) {
  const composer = strings.terminal.dialogue.composer;
  const terminalDescription = createUniqueId();
  return (
    <Show when={props.controls.managedLaunchFor(props.terminal, props.roster)}>
      {(launch) => {
        const refusal = () => {
          const current = launch();
          return current.state === "preparing" ? undefined : current;
        };
        const instead = () => {
          const current = launch();
          return current.state === "preparing" ? current.instead : undefined;
        };
        return (
          <Show
            when={refusal()}
            fallback={
              <Show when={!props.controls.checkingCharges()}>
                <p class="core-progress" role="status">
                  {instead() ? composer.downloading : composer.preparing}
                  <Show when={!instead() && props.controls.startLate()}>
                    {(late) => <span class="core-progress-late">{late()}</span>}
                  </Show>
                </p>
                <Show when={instead()}>
                  {(start) => (
                    <div class="managed-notice-actions">
                      <button type="button" onClick={() => start()()}>
                        {composer.runInTerminal}
                      </button>
                    </div>
                  )}
                </Show>
              </Show>
            }
          >
            {(failure) => (
              <div
                class="role-tab-limit managed-notice press-answer"
                role="alert"
                ref={(element) => props.answer?.place(element)}
                onClick={(event) => props.answer?.again(event)}
              >
                <p>
                  {failure().state === "package_unavailable"
                    ? fetchFailedText(failure().failure)
                    : composer.versionMismatch}
                </p>
                <div class="managed-notice-actions" ref={requireFreshEnter}>
                  <Show when={failure().retry}>
                    {(retry) => (
                      <button
                        type="button"
                        disabled={props.controls.busy()}
                        onClick={() => retry()()}
                      >
                        {composer.prepareAgain}
                      </button>
                    )}
                  </Show>
                  <Show when={failure().run}>
                    {(run) => (
                      <>
                        <Show when={!failure().startsNew}>
                          <span
                            id={terminalDescription}
                            class="visually-hidden"
                          >
                            {composer.startsInTerminal}
                          </span>
                        </Show>
                        <button
                          class="link-button"
                          type="button"
                          aria-describedby={
                            failure().startsNew
                              ? undefined
                              : terminalDescription
                          }
                          disabled={props.controls.busy()}
                          onClick={() => run()()}
                        >
                          {failure().startsNew
                            ? composer.newInTerminal
                            : composer.runInTerminal}
                        </button>
                      </>
                    )}
                  </Show>
                </div>
              </div>
            )}
          </Show>
        );
      }}
    </Show>
  );
}

/** ADE-665: a read that the core refused, and a way to ask again while there is a core to ask. */
function FailedRead(props: { text: string; again?: () => void }) {
  return (
    <div class="role-tab-limit" role="alert">
      <p>{props.text}</p>
      <Show when={props.again}>
        <button type="button" onClick={() => props.again?.()}>
          {strings.wizard.agents.retry}
        </button>
      </Show>
    </div>
  );
}

type RoleTabHeaderProps = {
  /** The rosters show only the stopped role's start action. */
  startOnly?: boolean;
  rosterStart?: (fresh: boolean) => string;
  /** A project keeps its terminal header mounted while another tab is open. */
  visible?: boolean;
  terminal: Common_Terminal;
  controls: ProjectTerminalActions;
  sandbox?: true;
  /** Single-agent mode: a second role is refused, and says why (adapters.md 9). */
  single?: true;
  /** Single-agent mode: «Диалог» brings the agent's terminal into view. */
  onDialog?: () => void;
  heldTask?: string;
  onModeSwitch?: (managed: boolean) => boolean;
  modeSwitchBusy?: boolean;
  stoppedStartMount?: HTMLDivElement;
  stoppedNotesMount?: HTMLDivElement;
  /** A refusal already answers beneath the action on this screen. */
  startRefused?: boolean;
  /** The palette's Terminal action selects the terminal view. */
  onScreen?: () => void;
  /** control.md 6.4: «Открыть вкладку» brings the tab's own screen into view. */
  onOpenTab?: () => void;
  /** The task the role holds, for the line that says why it stopped. */
  task?: RoleTask | null;
  /** The folder, branch and task the agent works on, for «⋯» (ADE-539). */
  places?: RolePlaces;
  /**
   * The header sits in the same card as the project's terminal tabs.
   * The selected tab names the agent, and the line holds only its client,
   * state and facts; the rest of the facts are in «⋯».
   */
  folded?: boolean;
  compact?: boolean;
  launchers?: JSX.Element;
  terminalTools?: JSX.Element;
  viewSwitch?: () => JSX.Element;
  /**
   * ADE-266 B2: the short state of the notice the role's Dialogue blocks
   * on. It stands in for «Ждёт первого сообщения» or an unknown state, which
   * would hide what the Dialogue asks for.
   */
  notice?: string;
  /** The Dialogue in view beside this header asks for the Codex setup itself. */
  codexNoticeShown?: boolean;
  accountPlan?: ReturnType<typeof useRoleAccountPlan>;
};

export function RoleTabHeader(props: RoleTabHeaderProps) {
  const { header, startLine } = createRoleTab(props);
  if (header !== undefined) return header;
  const line = startLine();
  return (
    <>
      <RoleAction {...line.action} />
      {line.checkCharges()}
    </>
  );
}

/** The guarded start action and the account it shows before the press. */
export function createRoleStartLine(
  props: Pick<
    RoleTabHeaderProps,
    "terminal" | "controls" | "sandbox" | "startRefused"
  >,
) {
  return createRoleTab({
    startOnly: true,
    get terminal() {
      return props.terminal;
    },
    get controls() {
      return props.controls;
    },
    get sandbox() {
      return props.sandbox;
    },
    get startRefused() {
      return props.startRefused;
    },
  }).startLine();
}

export function stoppedThresholdAccount(
  terminal: Common_Terminal,
  controls: ProjectTerminalActions,
  sandbox?: boolean,
) {
  const agent = terminal.agent;
  if (
    terminal.state === "running" ||
    sandbox ||
    agent?.gate_stop?.gate !== "project_threshold" ||
    controls.savedModel(agent.role_id).local ||
    !controls.client()?.welcome.features.includes("account_limit_policy")
  )
    return undefined;
  return terminal.accounts?.find(
    (binding) => binding.client === agent.session.client,
  )?.account_id;
}

function createRoleTab(props: RoleTabHeaderProps) {
  const heading = createUniqueId();
  const local = () =>
    props.controls.savedModel(props.terminal.agent!.role_id).local;
  const server = strings.terminal.single.local;
  const refusal = () => {
    const reason = agent().last_error;
    if (!local() || !reason) return;
    if (reason === "local_turn") return server.turn;
    if (reason === "local_key") return server.keyError;
    if (reason === "local_load") return server.load(local()!.model);
    if (reason === "local_server") return server.stopped;
  };
  const accountPlan =
    props.accountPlan ??
    useRoleAccountPlan({
      actions: props.controls.accounts,
      terminal: () =>
        props.rosterStart || props.sandbox || local()
          ? undefined
          : props.terminal,
      refusal: () => props.controls.operationError(),
    });
  const planHref = () =>
    `/?project=${encodeURIComponent(props.controls.projectId())}&tab=settings#project-account-plan`;
  const folded = () => props.folded === true;
  const blocked = () =>
    props.notice &&
    props.terminal.state === "running" &&
    !waitsForKey(props.terminal) &&
    props.terminal.agent?.state === "unknown"
      ? props.notice
      : undefined;
  // control.md section 10: the set, the starter, a keep and the launch.
  const control = useRoleControl(() => props.terminal.agent?.role_id);
  const controlActions = useControlActions();
  const controlPending = () =>
    props.stoppedNotesMount &&
    props.terminal.agent?.role_id &&
    !control() &&
    controlActions()?.rolesReady() === false;
  const recovery = useRoleRecovery(() => props.terminal.agent?.role_id);
  const back = () => comesBack(props.terminal, recovery());
  const namesReset = () => {
    const current = back();
    return current?.kind === "waiting" && Boolean(current.resetAccount);
  };
  /** Why the agent is still down and what the person has to do. */
  const backNote = () => {
    const current = back();
    return current && comesBackNote(current, props.terminal.agent?.client);
  };
  const title = () => props.terminal.title;
  const canSetSandbox = () =>
    !props.sandbox && props.controls.worktreeSandbox() !== undefined;
  const roleSets = useRoleSets(() => props.controls.projectId());
  const canChangeSet = () => roleSets().some((set) => set !== control()?.set);
  const canEditCompaction = useRoleCompaction(
    () => agent().role_id,
    () => control()?.set,
    () => agent().client,
  );
  const launch = () => unverifiedLaunch(control(), props.terminal);
  const launchWarning = () =>
    waitsForKey(props.terminal) || explainsLaunch(props.terminal)
      ? null
      : launch();
  const summary = () =>
    launchWarning() ? strings.control.role.unverified : badge();
  const [setForm, setSetForm] = createSignal(false);
  const replaceDraft = untrack(() => props.controls.replaceDraft);
  // «Обзор» and «Терминалы» have a header each for the same role. An agent that
  // was replaced meanwhile has another generation, and its form stays closed.
  const replaceForm = () =>
    `${props.single ? "overview" : "terminals"}:${props.terminal.agent!.role_id}:${props.terminal.generation}`;
  const [panel, setPanel] = createSignal<
    | "replace"
    | "move"
    | "recovery"
    | "compaction"
    | "sandbox"
    | "language"
    | "permission"
    | "client"
    | undefined
  >(
    !props.startOnly &&
      untrack(() =>
        replaceDraft.isOpen(replaceForm(), props.terminal.agent!.session.id),
      )
      ? "replace"
      : undefined,
  );
  const optionsOpen = () => panel() !== undefined;
  const replacing = () => panel() === "replace";
  const moving = () => panel() === "move";
  const optionsTitle = () => {
    switch (panel()) {
      case "replace":
        return strings.handover.title;
      case "move":
        return text.moveAction;
      case "sandbox":
        return strings.worktreeSandbox.label;
      case "language":
        return strings.answerLanguage.label;
      case "permission":
        return strings.rolePermission.label;
      case "client":
        return strings.terminal.single.client;
      case "compaction":
        return strings.control.role.compactionSettings;
      default:
        return strings.control.recovery.title;
    }
  };
  let optionsForm: HTMLFormElement | undefined;
  const restored = () =>
    props.controls
      .restoredRoles()
      .find(
        (entry) =>
          entry.terminal_id === props.terminal.id &&
          ((entry.state === "interrupted" &&
            entry.generation === props.terminal.generation) ||
            ((entry.state === "continued" ||
              entry.state === "interrupted" ||
              entry.state === "started_new") &&
              entry.generation + 1 === props.terminal.generation)),
      );
  const restoreLimit = () => props.terminal.restore_limit;
  const [removing, setRemoving] = createSignal(false);
  /** The account the move dialog names; empty names its first target. */
  const [moveTo, setMoveTo] = createSignal("");
  const moveToId = createUniqueId();
  const moveBillingId = createUniqueId();
  const confirmNoteId = createUniqueId();
  const confirmCloudId = createUniqueId();
  // ADE-58 N2: an action that stops a working agent asks first. The question
  // stays bound to the role and generation it was asked about: if another
  // connection restarted the agent meanwhile, «Да» sends nothing (B1).
  const [pending, setPending] = createSignal<{
    label: string;
    target: RoleTarget;
    connection: ReturnType<ProjectTerminalActions["client"]>;
    run: (
      target: RoleTarget,
      named?: ShownResolution,
      planAccount?: string,
    ) => void;
    /** What is lost, where the usual warning does not say it. */
    warning?: string;
    /** The account it starts on, in a project with a plan. */
    account?: string;
    cost?: string;
    here?: () => boolean;
    checksCharges?: () => boolean;
    accountId?: string;
    resolve?: Pick<ShownResolution, "request" | "session">;
    conversation?:
      | { source: "plan"; awaiting?: () => boolean }
      | { source: "resolve" }
      | { source: "recent"; paidElsewhere?: Common_PaidElsewhere };
  }>();
  const [confirmedCharge, setConfirmedCharge] = createSignal(false);
  const chargeProgress = createChargeProgress(
    props.controls.awaitsCore,
    props.controls.trackChargeCheck,
    props.controls.accounts,
  );
  createEffect(
    () => confirmedCharge() && !props.controls.busy(),
    (settled) => {
      if (!settled) return;
      setConfirmedCharge(false);
      setPending(undefined);
    },
  );
  /** The agent was restarted under a question: the place that says so. */
  const [restarted, setRestarted] = createSignal<"page" | "window">();
  const consentRoute = useConsentRoute();
  createEffect(
    () => pending()?.here?.(),
    (here) => {
      if (here === false) setPending(undefined);
    },
  );
  let confirmButton: HTMLButtonElement | undefined;
  let confirmCancel: HTMLButtonElement | undefined;
  const [confirmFocused, setConfirmFocused] = createSignal(false);
  const guarded =
    (
      label: string,
      run: (
        target: RoleTarget,
        named?: ShownResolution,
        planAccount?: string,
      ) => void,
      warning?: string,
      account?: string,
      cost?: string,
      checksCharges?: () => boolean,
      accountId?: string,
      resolve?: Pick<ShownResolution, "request" | "session">,
      conversation?: NonNullable<ReturnType<typeof pending>>["conversation"],
    ) =>
    () => {
      setRestarted(undefined);
      const shown = target();
      if (props.terminal.state !== "running") {
        run(shown);
        return;
      }
      const here =
        cost || resolve || accountId || conversation
          ? consentRoute()
          : undefined;
      setPending({
        label,
        target: shown,
        connection: props.controls.client(),
        run,
        warning,
        account,
        cost,
        here,
        checksCharges,
        accountId,
        resolve,
        conversation,
      });
      onSettled(() => {
        if (here?.() !== false)
          focusQuietly(
            cost || resolve || checkingPayer() || readConfirmCost()
              ? confirmCancel
              : confirmButton,
          );
      });
    };
  const confirmationBusy = () => busyReason() || props.controls.busy();
  const confirmationBlock = () => {
    if (
      checkingPayer() ||
      readConfirmationAccount() !== confirmationAccount() ||
      readPlanAccount() !== confirmPlanAccount() ||
      readConfirmAccountLine() !== confirmAccountLine() ||
      readConfirmCost() !== confirmCost()
    )
      return "checking";
    if (restartWarningIsNew()) return "warning";
    if (confirmationBusy()) return "busy";
  };
  // The menu press can still hold the old terms when Yes first takes focus.
  const keepConfirmFocus = () =>
    confirmationBlock() === "checking" &&
    (confirmFocused() || (!checkingPayer() && !confirmationBusy()));
  const confirm = (action: NonNullable<ReturnType<typeof pending>>) => {
    if (blurredPress() || confirmationBlock()) return;
    if (action.here?.() === false) {
      setPending(undefined);
      return;
    }
    const now = target();
    if (
      action.connection !== props.controls.client() ||
      now.role_id !== action.target.role_id ||
      now.expect_generation !== action.target.expect_generation
    ) {
      setPending(undefined);
      // The question stood in the open window, and its answer is said there.
      setRestarted(optionsOpen() ? "window" : "page");
      return;
    }
    const named = confirmationAccount();
    const planAccount = confirmPlanAccount();
    if (action.checksCharges?.()) setConfirmedCharge(true);
    else setPending(undefined);
    action.run(action.target, named, planAccount);
  };
  const agent = () => props.terminal.agent!;
  const copyRole = createMemo(
    () => {
      if (
        props.startOnly ||
        props.visible === false ||
        agent().client !== "claude_code" ||
        props.terminal.state === "running" ||
        props.terminal.state === "starting"
      )
        return;
      const client = props.controls.client();
      const role = props.controls
        .projectRoles()
        ?.find(({ id }) => id === agent().role_id);
      if (!client || !role || !agent().session.id) return;
      return {
        client,
        key: role.key,
        role: role.id,
        session: agent().session.id,
        generation: props.terminal.generation,
      };
    },
    {
      equals: (previous, next) =>
        previous?.client === next?.client &&
        previous?.key === next?.key &&
        previous?.role === next?.role &&
        previous?.session === next?.session &&
        previous?.generation === next?.generation,
    },
  );
  type Copy = NonNullable<
    NonNullable<Result<"terminal.list">["past_sessions"]>["ownership_copy"]
  >;
  const [copyAnswer, setCopyAnswer] = createSignal<{
    request: NonNullable<ReturnType<typeof copyRole>>;
    copy: Copy;
  }>();
  const [copyFailure, setCopyFailure] = createSignal<unknown>();
  createEffect(copyRole, (request) => {
    setCopyFailure(undefined);
    if (!request) return;
    let live = true;
    void request.client
      .request("terminal.list", {
        project_id: props.controls.projectId(),
        past_sessions: { client: "claude_code", role_key: request.key },
      })
      .then(
        ({ past_sessions }) => {
          const copy = past_sessions?.ownership_copy;
          if (live && copy) setCopyAnswer({ request, copy });
        },
        () => undefined,
      );
    return () => {
      live = false;
    };
  });
  const foundCopy = () => {
    const answer = copyAnswer();
    return answer && answer.request === copyRole() ? answer : undefined;
  };
  const copyTime = createUniqueId();
  const tabModel = () =>
    (props.terminal.state === "running" ? agent().observed_model : undefined) ??
    agent().model;
  const tabDefaults = () => !props.sandbox && !tabModel() && !agent().effort;
  const [accountsAsked, setAccountsAsked] = createSignal(0);
  const readAccounts = createPageRead<readonly Common_Account[]>();
  // ADE-1238: asked from an effect, so that the page does not wait for the
  // answer. The last list stands until the next one, and only for its own
  // client.
  const [accountsRead, setAccountsRead] = createSignal<
    PageRead<readonly Common_Account[]>
  >({ of: "" });
  createEffect(
    () => {
      accountsAsked();
      const core = props.controls.client();
      return {
        core,
        client: agent().client,
        none:
          props.rosterStart ||
          props.sandbox ||
          (core && !core.welcome.features.includes("accounts")),
      };
    },
    ({ core, client, none }) => {
      if (untrack(accountsRead).of !== client) setAccountsRead({ of: client });
      let active = true;
      void readAccounts(
        client,
        none
          ? () => Promise.resolve([])
          : core &&
              (() =>
                core
                  .request("account.list", { client })
                  .then((result) => result.accounts)),
      ).then((read) => {
        if (active) setAccountsRead(read);
      });
      return () => {
        active = false;
      };
    },
  );
  const accounts = () => accountsRead().value ?? [];
  const currentAccount = () => props.terminal.accounts?.[0]?.account_id;
  const moveTargets = () => targetsOf(accounts(), currentAccount());
  // ADE-96: the choice stays among the targets offered now; until one is
  // chosen, and when the chosen one leaves the list, the first is named, as
  // the native select it replaced named its first option.
  const moveChoice = (targets = moveTargets()) =>
    targets.some((account) => account.id === moveTo())
      ? moveTo()
      : (targets[0]?.id ?? "");
  const [billingAsked, setBillingAsked] = createSignal(0);
  const moveRequest = createMemo(
    () =>
      [
        moving(),
        props.controls.client(),
        props.terminal.id,
        props.terminal.generation,
        moving() ? moveChoice() : "",
        billingAsked(),
        currentAccount(),
        agent().session.client,
        agent().session.id,
        agent().session.bound_by,
        agent().session.bound_at,
        agent().session.verification,
        agent().session.resumable,
        props.terminal.state,
        agent().state,
      ] as const,
    { equals: sameStamp },
  );
  const [moveAnswer, setMoveAnswer] = createSignal<{
    request: ReturnType<typeof moveRequest>;
    read: PageRead<boolean>;
  }>();
  const [moveDisconnected, setMoveDisconnected] =
    createSignal<ReturnType<typeof moveRequest>>();
  const [slowMove, setSlowMove] =
    createSignal<ReturnType<typeof moveRequest>>();
  createEffect(moveRequest, (request) => {
    const [open, client, terminal_id, expect_generation, of] = request;
    if (!open || !client || !of) return;
    let active = true;
    const timer = setTimeout(() => setSlowMove(request), WARNING_STANDS_MS);
    const finish = (read: PageRead<boolean>) => {
      if (active && request === moveRequest()) setMoveAnswer({ request, read });
    };
    void client
      .request("account.move.preview", {
        terminal_id,
        expect_generation,
        to_account_id: of,
      })
      .then(
        (answer) => finish({ of, value: answer.billing_route_verified }),
        (failed) => {
          if (!notConnected(failed)) finish({ of, failed });
          else if (active && request === moveRequest())
            setMoveDisconnected(request);
        },
      );
    return () => {
      active = false;
      clearTimeout(timer);
    };
  });
  const movePreview = () => {
    const answer = moveAnswer();
    return answer?.request === moveRequest() ? answer.read : undefined;
  };
  const moveBillingStatus = () => {
    const request = moveRequest();
    if (!request[0] || !request[4] || movePreview()) return undefined;
    if (!request[1] || moveDisconnected() === request) return text.disconnected;
    return strings.accounts.plan.checking;
  };
  // ADE-591: a refusal over the billing is later than the answer it contradicts, and stands
  // until the core answers again.
  const [refusedBilling, setRefusedBilling] = createSignal<PageRead<boolean>>();
  const moveVerified = (read: PageRead<boolean>) =>
    read.value === true && read !== refusedBilling();
  // The move form's notices, over its button.
  const press = createPress();
  const blurredPress = trackBlurredPress();
  const shownMoveBilling = press.hold(() => {
    const status = moveBillingStatus();
    if (status === undefined) return undefined;
    return {
      status,
      visible: status === text.disconnected || slowMove() === moveRequest(),
    };
  });
  const [confirmLookup, setConfirmLookup] = createSignal<{
    ask: NonNullable<NonNullable<ReturnType<typeof pending>>["resolve"]>;
    named?: ShownResolution;
  }>();
  const [planPayerExpired, setPlanPayerExpired] = createSignal(false);
  createEffect(pending, (action) => {
    setConfirmLookup(undefined);
    setPlanPayerExpired(false);
    if (action?.conversation?.source === "plan") {
      const timer = setTimeout(() => setPlanPayerExpired(true), PAYER_REPLY_MS);
      return () => clearTimeout(timer);
    }
    const ask = action?.resolve;
    if (!ask) return;
    const actions = untrack(props.controls.accounts);
    if (!actions) {
      setConfirmLookup({ ask });
      return;
    }
    let active = true;
    const finish = (named?: ShownResolution) => {
      if (!active) return;
      active = false;
      clearTimeout(timer);
      if (pending() === action && props.controls.client() === action.connection)
        setConfirmLookup({ ask, named });
    };
    const timer = setTimeout(() => finish(), PAYER_REPLY_MS);
    void actions.resolve(ask.request).then(
      (resolution) => {
        const expected = ask.request.account_id;
        finish(
          hasBinding(resolution) &&
            resolution.binding.client === ask.request.client &&
            (!expected || resolution.binding.account_id === expected)
            ? { ...ask, resolution }
            : undefined,
        );
      },
      () => finish(),
    );
    return () => {
      active = false;
      clearTimeout(timer);
    };
  });
  const waitingForPlanPayer = () => {
    const conversation = pending()?.conversation;
    return (
      conversation?.source === "plan" &&
      (conversation.awaiting?.() || launchPreviews.resume.loading())
    );
  };
  const payerPending = () => {
    const action = pending();
    if (action?.conversation?.source === "plan")
      return waitingForPlanPayer() && !planPayerExpired();
    const ask = action?.resolve;
    return Boolean(ask && confirmLookup()?.ask !== ask);
  };
  const shownPayerPending = press.hold(payerPending);
  const checkingPayer = () => payerPending() || shownPayerPending();
  const readConfirmationAccount = () => {
    const result = confirmLookup();
    return result?.ask === pending()?.resolve ? result?.named : undefined;
  };
  const confirmationAccount = press.hold(readConfirmationAccount);
  const readConfirmPlan = () =>
    pending()?.conversation?.source === "plan"
      ? launchPreviews.resume.preview()
      : undefined;
  const readPlanAccount = () => shownAccount(readConfirmPlan());
  const confirmPlanAccount = press.hold(readPlanAccount);
  const readConfirmCost = () => {
    const action = pending();
    if (!action) return;
    const actions = props.controls.accounts();
    const named = readConfirmationAccount();
    const plan = readConfirmPlan();
    const id = shownAccount(plan) ?? action.accountId;
    const account = named
      ? liveResolution(named.resolution, actions).account
      : actions?.list().find((row) => row.id === id);
    const accountCost = account
      ? accountCostHint(account)
      : id === action.accountId
        ? action.cost
        : strings.core.launchAccount.maybePaidStart;
    if (!action.conversation) {
      if (action.resolve && !named)
        return payerPending()
          ? undefined
          : strings.core.launchAccount.maybePaidStart;
      return accountCost;
    }
    const payer = named
      ? named.resolution.paid_elsewhere
      : action.conversation.source === "plan"
        ? plan?.paid_elsewhere
        : action.conversation.source === "recent"
          ? action.conversation.paidElsewhere
          : undefined;
    const unknown =
      (action.conversation.source === "resolve" && !named) ||
      (action.conversation.source === "plan" &&
        (!plan || waitingForPlanPayer()));
    const warning =
      unknown && !payerPending()
        ? strings.core.launchAccount.maybePaidStart
        : conversationPayerWarning(payer, account, {
            client: "codex",
            resume: true,
          });
    return (
      [warning, warning !== accountCost ? accountCost : undefined]
        .filter(Boolean)
        .join(" ") || undefined
    );
  };
  const confirmCost = press.hold(readConfirmCost);
  const restartWarning = createMemo(() => {
    const action = pending();
    return action?.resolve && !action.conversation ? confirmCost() : undefined;
  });
  const [shownRestartWarning, setShownRestartWarning] = createSignal<string>();
  createEffect(restartWarning, (warning) => {
    setShownRestartWarning(undefined);
    if (!warning) return;
    const timer = setTimeout(
      () => setShownRestartWarning(warning),
      WARNING_STANDS_MS,
    );
    return () => clearTimeout(timer);
  });
  const restartWarningIsNew = () =>
    restartWarning() !== shownRestartWarning() && Boolean(restartWarning());
  createEffect(readConfirmCost, (cost, previous) => {
    if (cost && cost !== previous && document.activeElement === confirmButton)
      focusQuietly(confirmCancel);
  });
  const readConfirmAccountLine = () => {
    const named = readConfirmationAccount();
    return named
      ? resolutionLine(
          liveResolution(named.resolution, props.controls.accounts()),
          named.session,
        )
      : pending()?.conversation?.source === "plan"
        ? (launchAccount("resume") ?? pending()?.account)
        : pending()?.account;
  };
  const confirmAccountLine = press.hold(readConfirmAccountLine);
  const losesLine = press.hold(() => props.terminal.unsent_line);
  const moveUnverified = () => {
    const read = movePreview();
    return read !== undefined && !moveVerified(read);
  };
  const moveTerms = createMemo(
    () => [movePreview(), moveUnverified()] as const,
    {
      equals: sameStamp,
    },
  );
  const pressedMoveTerms = press.hold(moveTerms);
  const billingUnverified = () =>
    pressedMoveTerms()[0] === movePreview() && pressedMoveTerms()[1];
  const billingUnread = () => Boolean(movePreview()?.failed);
  const canAskBilling = press.hold(() => Boolean(props.controls.client()));
  // The second of two quick presses can come together with the warning: one counts only when
  // the warning has stood for this answer and target.
  const warningDrawn = createMemo(() =>
    billingUnverified() ? movePreview() : undefined,
  );
  const [warningStood, setWarningStood] = createSignal<PageRead<boolean>>();
  createEffect(warningDrawn, (drawn) => {
    setWarningStood(undefined);
    if (!drawn) return;
    const timer = setTimeout(() => setWarningStood(drawn), WARNING_STANDS_MS);
    return () => clearTimeout(timer);
  });
  const warningIsNew = () =>
    moveUnverified() && warningStood() !== movePreview();
  // The account as the core last published it, with its ceiling's state.
  const liveAccount = () =>
    props.controls
      .accounts()
      ?.list()
      .find((account) => account.id === currentAccount());
  // ADE-1238: asked from an effect, so that the page does not wait for the
  // answer. The core's freshness time stands until the next answer.
  const [restoreLimitFreshMs, setRestoreLimitFreshMs] = createSignal<
    number | null
  >(null);
  createEffect(
    () => {
      if (restoreLimit()?.resets_at !== null) return null;
      const client = props.controls.client();
      return client?.welcome.features.includes("usage") ? client : null;
    },
    (client) => {
      if (!client) {
        setRestoreLimitFreshMs(null);
        return;
      }
      let active = true;
      void client
        .request("usage.limits", {})
        .catch(() => null)
        .then((limits) => {
          if (active) setRestoreLimitFreshMs(limits?.fresh_ms ?? null);
        });
      return () => {
        active = false;
      };
    },
  );
  const restoreResumeAt = () => {
    const limit = restoreLimit();
    if (limit?.resets_at) return Date.parse(limit.resets_at);
    if (!limit) return undefined;
    const reading = (
      liveAccount() ??
      accounts().find((account) => account.id === currentAccount())
    )?.limits;
    const freshMs = restoreLimitFreshMs();
    if (reading?.verdict === "full" && freshMs !== null) {
      // The core accepts a reading through its last millisecond of freshness.
      return Date.parse(reading.read_at) + freshMs + 1;
    }
  };
  // Moves on when a reason the header shows reaches its reset time.
  const [clock, setClock] = createSignal(Date.now());
  // ADE-413: what the role's launch says about its client's hooks.
  const hooks = () =>
    hookStatus({
      terminal: props.terminal,
      now: clock(),
      launchNoticeShown: launch() !== null,
    });
  const hookProblem = () => {
    const { kind, place } = hooks();
    const inDialogue =
      props.codexNoticeShown &&
      (kind === "not_approved" || kind === "not_recognised");
    return place === "problem" && !inDialogue ? kind : undefined;
  };
  // The project's share of the role's account, read again when the account's
  // reading or the project's settings change, and at a shown reset time
  // (accounts.md 4.4). ADE-1238: the page does not wait for this answer. Read
  // inside a memo, it held everything written in the same moment as what the
  // read follows, and on a return of the core that is the connection's own
  // state: the banner of a stopped core stood, and a press was not taken, for
  // as long as the core left the read unanswered.
  const [projectShare, setProjectShare] = createSignal<Pick<
    RoleGate,
    "limit" | "gate"
  > | null>(null);
  /** The project and account of the share that stands. */
  let shareOf: string | null = null;
  createEffect(
    () => {
      const actions = props.controls.accounts();
      const project = props.terminal.project_id;
      const id = currentAccount();
      if (props.rosterStart || props.sandbox || !actions || !project || !id)
        return null;
      liveAccount();
      clock();
      actions.projectRevision(project);
      return { actions, project, id };
    },
    (asked) => {
      // The last answer stands until the next one, but only for its own
      // account: another account's share is not this one's.
      const of = asked && `${asked.project}:${asked.id}`;
      if (of !== shareOf) setProjectShare(null);
      shareOf = of;
      if (!asked) return;
      const { actions, project, id } = asked;
      let active = true;
      void actions
        .getProject(project)
        .catch(() => null)
        .then((result) => {
          if (!active) return;
          const gate = result?.shares?.find((share) => share.account_id === id);
          setProjectShare(
            gate ? { limit: result?.settings.limit_share_percent, gate } : null,
          );
        });
      return () => {
        active = false;
      };
    },
  );
  // ADE-531: whether the core would move this session by itself (accounts.md
  // 5.3), asked only while a line that may stand unsent holds that move.
  const [movesItself, setMovesItself] = createSignal(false);
  createEffect(
    () => {
      const actions = props.controls.accounts();
      const project = props.terminal.project_id;
      return {
        actions:
          !props.rosterStart &&
          props.terminal.unsent_line &&
          agent().state === "at_limit"
            ? actions
            : null,
        project,
        plan: accountPlan.enabled(),
        from: currentAccount(),
        revision: project && actions?.projectRevision(project),
      };
    },
    ({ actions, project, plan, from }) => {
      setMovesItself(false);
      if (!actions || !project) return;
      let active = true;
      const saved = plan
        ? actions.getPlan(project).then((result) => result.plan)
        : actions.getProject(project).then((result) => result.settings);
      void saved
        .then((rules) => {
          if (active && rules)
            setMovesItself(
              rules.auto_move &&
                rules.allowed.some((entry) => entry.account_id !== from),
            );
        })
        .catch(() => undefined);
      return () => {
        active = false;
      };
    },
  );
  const lineHoldsMove = () =>
    props.terminal.unsent_line === true && movesItself() && !moveBlock();
  const gates = (): RoleGate[] => {
    const account = liveAccount();
    const share = projectShare();
    return [
      {
        kind: "ceiling",
        limit: account?.limit_ceiling_percent,
        gate: account?.ceiling,
        never: unmeasured(account),
      },
      { kind: "share", limit: share?.limit, gate: share?.gate },
    ];
  };
  // The limit that stopped the role is over and only the person starts it. An account
  // that has reached its next limit since still refuses the start, and its line says so.
  const limitOver = () =>
    reachedLimit()
      ? null
      : limitOverLine(
          agent().gate_stop,
          clock(),
          props.terminal.limit_goes_on,
          props.terminal.limit_room,
        );
  // Why the role stopped, stops at the end of its turn or cannot start.
  const gateReason = () =>
    commandWaitLine(
      limitOver() ??
        roleGateLine(
          agent().gate_stop,
          gates(),
          clock(),
          props.terminal.limit_goes_on,
          namesReset() ? currentAccountLabel() : null,
        ),
      props.terminal.gate_waits_until,
      clock(),
    );
  /** The role account's reading, as the core last published it or listed it. */
  const readingAccount = () =>
    liveAccount() ??
    accounts().find((account) => account.id === currentAccount());
  const readingWindows = () =>
    accountLimitWindows(readingAccount(), tabModel() ?? "");
  /** The resets of the limits the session and the account's reading report. */
  const limitResets = () => [
    agent().limit?.resets_at,
    ...readingWindows()
      .filter((window) => window.reached)
      .map((window) => window.resets_at),
  ];
  // ADE-423: this session sends no limit reading, so the account's last one
  // is from before it or from another session, and is not shown as current.
  const limitUnread = () => agent().notes.includes("statusline_unavailable");
  // ADE-183: the account at its limit, from the session's own stop or a
  // reached window of the reading, until that reset passes. The account has
  // room again once every reached window has reset, so the latest reset shows.
  const reachedLimit = () => {
    const now = clock();
    const current = (at: string | null | undefined) =>
      !at || Date.parse(at) > now;
    // The core has proved that the session's own limit is over (ADE-529).
    const own = resetWait() ? undefined : agent().limit;
    const resets = [
      ...(own && current(own.resets_at) ? [own.resets_at] : []),
      ...readingWindows()
        .filter(
          (window) =>
            window.reached &&
            current(window.resets_at) &&
            // An older reading holds only until the reset it names.
            (window.resets_at || !limitUnread()),
        )
        .map((window) => window.resets_at),
    ];
    if (resets.length === 0) return undefined;
    const known = resets
      .filter((at): at is string => at != null)
      .sort((a, b) => Date.parse(b) - Date.parse(a));
    return { resetsAt: known[0] ?? null };
  };
  /** ADE-570: files that a compaction took from the agent at work. */
  const rereadNote = () => {
    clock();
    return props.terminal.state === "running"
      ? rereadNotice(control())
      : undefined;
  };
  createEffect(
    () => {
      const reset = restoreResumeAt();
      if (props.rosterStart)
        return reset != null && reset > clock() ? reset : undefined;
      const gate = nextGateReset(agent().gate_stop, gates(), clock());
      const limits = limitResets()
        .filter((at): at is string => at != null)
        .map((at) => Date.parse(at));
      const report = hookReportDue(hooks(), props.terminal);
      const slowed = accountPlan.preview.result()?.active?.slowed_from?.until;
      const room = slowed ? Date.parse(slowed) : null;
      // At midnight the line about the files gets the day of its time.
      const day = rereadNote() ? new Date(clock()).setHours(24, 0, 0, 0) : null;
      const command = props.terminal.gate_waits_until;
      const stop = command ? Date.parse(command) : null;
      const delay = props.terminal.account_return_delay;
      const returnAt = delay ? Date.parse(delay.show_at) : null;
      const reason = delay?.reason;
      const returnUntil =
        reason?.kind === "blocked" && reason.until
          ? Date.parse(reason.until)
          : null;
      return [
        gate,
        reset,
        report,
        room,
        day,
        stop,
        returnAt,
        returnUntil,
        ...limits,
      ]
        .filter((at): at is number => at != null && at > clock())
        .sort((a, b) => a - b)[0];
    },
    (at) => {
      if (at == null) return;
      // The longest wait a timer takes. Early, or with the clock set back, the
      // clock still moves on to `due`, or the same time would set no new timer.
      const due = Math.min(at, Date.now() + 2_147_483_647);
      const timer = setTimeout(
        () => setClock(Math.max(due, Date.now())),
        Math.max(0, due - Date.now()),
      );
      return () => clearTimeout(timer);
    },
  );
  const currentAccountLabel = () =>
    (props.rosterStart
      ? liveAccount()
      : accounts().find((account) => account.id === currentAccount())
    )?.label ?? null;
  const [checkedMove, setCheckedMove] = createSignal<{
    accountId: string;
    generation: number;
  }>();
  const moveNotice = () => {
    if (
      props.sandbox ||
      !accountPlan.enabled() ||
      props.terminal.state !== "running"
    )
      return undefined;
    const current = readingAccount();
    if (!current) return undefined;
    const remaining = limitUnread()
      ? undefined
      : accountRemainingPercent(current, tabModel() ?? "", clock());
    if (!reachedLimit() && (remaining === undefined || remaining > 10))
      return undefined;

    const preview = accountPlan.preview.resultForState("running");
    const words = strings.core.launchAccount;
    const near = words.currentLimitNearlyUsed(current.label);
    const listed = accountPlan.preview.accounts();
    if (preview?.next) {
      const target = checkedMove();
      const { account_id, transition } = preview.next;
      const account = listed.find(({ id }) => id === account_id);
      if (
        transition === "resume" &&
        preview.auto_move &&
        target?.generation === props.terminal.generation &&
        target.accountId === account_id &&
        account?.overage === "none"
      )
        return { line: words.same(account.label), continues: true };
      return undefined;
    }

    const block = props.terminal.account_move_blocked;
    const check = moveChargeCheck(
      preview ?? (block?.from_account_id === current.id ? block : undefined),
      listed.length ? listed : accounts(),
    );
    if (check)
      return { checkAccountId: check.accountId, line: `${near} ${check.line}` };

    for (const { account_id, remaining_percent } of preview?.skipped ?? []) {
      if (remaining_percent === undefined) continue;
      const account = listed.find(({ id }) => id === account_id);
      if (
        !account ||
        account.overage !== "possible" ||
        (!account.extra_charges?.checked_at &&
          account.extra_charges?.source !== "person")
      )
        continue;
      return {
        line: `${near} ${words.moveChargesPossible(
          account.label,
          formatMoveQuota(remaining_percent),
        )}`,
      };
    }
  };
  const restoreLimitReason = () => {
    const reset = restoreLimit()?.resets_at;
    if (!reset && (restoreResumeAt() ?? 0) > clock())
      return strings.windowClose.resetUnknown;
    return strings.windowClose.waiting(
      currentAccountLabel(),
      restoreResetTime(reset),
      !adehqReturns(props.terminal, recovery()),
    );
  };
  // The role's handover (handover.md 4.4); while it is unfinished the core
  // refuses the role's other starts and moves (3.1).
  const roleHandover = () => props.controls.handover(agent().role_id);
  const handingOver = () => {
    const current = roleHandover();
    return (
      props.controls.handoverRunning(agent().role_id) ||
      (current !== undefined && unfinished(current))
    );
  };
  const handoverError = () => {
    const error = props.controls.handoverError(agent().role_id);
    // An admitted failure is on the handover's own record, shown below.
    return error instanceof CoreError && error.payload.admitted
      ? undefined
      : error;
  };
  // The generation the last «Заменить» was meant for.
  const [replaced, setReplaced] = createSignal<number>();
  /**
   * What runs after a refusal. The core refused before it admitted anything, so
   * the tab it was asked about still says; a lost connection leaves it unknown.
   */
  const handoverErrorNote = () => {
    if (
      !(handoverError() instanceof CoreError) ||
      !props.controls.client() ||
      props.terminal.generation !== replaced()
    )
      return undefined;
    if (props.terminal.state === "running") return runningLine("outgoing");
    if (props.terminal.state === "exited") return runningLine("none");
  };
  const busyWith = () =>
    !props.controls.client() || props.controls.elsewhere()
      ? "disconnected"
      : props.controls.busy() && !props.controls.awaitingFullLimit()
        ? "busy"
        : handingOver()
          ? "handover"
          : props.terminal.state === "starting"
            ? "starting"
            : undefined;
  const busyReason = () => {
    const kind = busyWith();
    return kind === "handover" ? strings.handover.busy : kind && text[kind];
  };
  // ADE-58 N4: Claude Code writes the session file with the first message.
  const sessionFileReason = () => moveSessionFileReason(props.terminal);
  const limitHolds = () => (restoreResumeAt() ?? 0) > clock();
  const resumeReason = () =>
    limitHolds() && !supportsFullLimit(props.controls.client())
      ? restoreLimitReason()
      : (busyReason() ?? sessionReason());
  /** Why the session itself cannot go on, apart from what the role waits for. */
  const sessionReason = () => {
    const { session, notes } = agent();
    if (notes.includes("lease_held")) return text.leaseHeld;
    if (agent().client === "codex" && !session.resumable)
      return text.codexResumeUnavailable;
    if (session.verification === "pending") return text.pending;
    if (session.verification === "unverified") return text.unverified;
    return sessionFileReason();
  };
  // ADE-191 B1: the «Заменить агента» panel names a lost connection in its
  // own words; the rest of the role tab keeps the shared line.
  const inPanel =
    (reason: () => string | undefined) => (): string | undefined =>
      props.controls.client() ? reason() : strings.handover.disconnected;
  // A stop during a handover ends it, as the core says (handover.md 3.1).
  const stopReason = () =>
    (handingOver() && props.controls.client() && !props.controls.busy()
      ? undefined
      : busyReason()) ??
    (props.terminal.state === "running" ? undefined : text.stopped);
  // Why the session cannot be moved yet (accounts.md 5.2): a move needs the
  // session at a limit whose windows are known. That it stands there and that
  // nothing reached it since only the core can tell, when it is asked.
  const moveReason = () => busyReason() ?? moveBlock();
  /** Why the session cannot move, apart from an operation it waits for. */
  const moveBlock = () =>
    moveSessionBlock(props.terminal, accountsRead().value, readingAccount());
  const ownMove = () => props.controls.moved(agent().role_id);
  followMove({
    client: () => props.controls.client(),
    move: () => (props.rosterStart ? undefined : ownMove()),
    told: (move) => props.controls.setMoved(move),
  });
  const moveLine = () => {
    const current = ownMove();
    if (!current) return undefined;
    if (current.state === "done")
      return text.moveDone(
        accounts().find((account) => account.id === current.to_account_id)
          ?.label ?? text.unknown,
      );
    if (current.state === "failed") {
      if (current.failure?.details.reason === "claude_copy_approval") {
        const account = accounts().find(
          ({ id }) => id === current.to_account_id,
        );
        if (account) return text.moveCopyApproval(account.label);
      }
      if (current.outcome === "rolled_back")
        return returnedForBilling(current)
          ? text.moveBillingReturned
          : text.moveRolledBack;
      if (current.outcome === "old_lost") return text.moveOldLost;
      if (current.failure?.code === "interrupted") return text.moveInterrupted;
      // Refused before the agent was stopped.
      return current.failure?.details.reason === "project_paused"
        ? strings.core.paused.refused
        : text.moveFailed;
    }
    return `${moveStepText(current) ?? text.moveFailed}. ${text.moving}`;
  };
  const ownMoveFirst = () => {
    const current = ownMove();
    return (
      !!current &&
      (current.failure?.details.reason === "claude_copy_approval" ||
        ownMoveSpeaks(current, accountPlan.preview.result()?.outcome))
    );
  };
  const switchLine = () =>
    ownMoveFirst() ? moveLine() : (accountPlan.outcome(clock()) ?? moveLine());
  const modelLine = () =>
    ownMoveFirst() ? undefined : accountPlan.otherModel();
  const target = (): RoleTarget => ({
    role_id: agent().role_id,
    expect_generation: props.terminal.generation,
  });
  const total = () => {
    if (!agent().usage) return undefined;
    const count = strings.number(usageTotal(props.terminal));
    return agent().notes.includes("usage_unreadable")
      ? `${count} · ${text.usageIncomplete}`
      : count;
  };
  const limitUnknown = () => limitUnread() && !reachedLimit();
  const stateClock = createMinuteClock(() =>
    Boolean(props.terminal.background),
  );
  const badge = () =>
    blocked() ?? roleStateLabel(props.terminal, recovery(), stateClock());
  const limit = () => {
    // The badge of the state says it already.
    if (reachedLimit())
      return badge() === text.state.at_limit ? undefined : text.limitReached;
    if (limitUnread()) return text.limitUnknown;
    return accountLimitLabel(readingAccount(), clock(), true, tabModel() ?? "");
  };

  // ADE-73: one action beside «Диалог» and «⋯», the rest in «⋯». ADE-183:
  // the one shown stops a working agent, else «Запустить» starts it.
  const lead = (): "stop" | "start" =>
    props.terminal.state === "running" ? "stop" : "start";
  const stopped = () => props.terminal.state !== "running";
  const startsFreshAfterRecovery = () => {
    const outcome = back();
    return (
      outcome?.kind === "failed" &&
      outcome.reason === "handover_transcript_unavailable"
    );
  };
  /** «Запустить» resumes the session when it can, else starts a new one. */
  const startsResume = () =>
    !startsFreshAfterRecovery() &&
    (Boolean(restoreLimit()) || (!props.sandbox && !resumeReason()));
  const defaultStartSession = (): LaunchSession =>
    startsResume() ? "resume" : "new";
  const [paletteStart, setPaletteStart] = createSignal<{
    terminal: string;
    generation: number;
    session: LaunchSession;
  }>();
  const paletteSession = () => {
    const choice = paletteStart();
    return stopped() &&
      choice?.terminal === props.terminal.id &&
      choice.generation === props.terminal.generation
      ? choice.session
      : undefined;
  };
  const readStartSession = () => paletteSession() ?? defaultStartSession();
  const startSession = press.hold(readStartSession);
  const startSessionLabel = (session: LaunchSession) =>
    session === "resume"
      ? text.resume
      : startsFreshAfterRecovery()
        ? text.startFreshAfterRecovery
        : text.newSession;
  /**
   * ADE-620: the client that the person chose, while the plan of the project would choose one. It
   * holds on a core without role control too, so it is read of the role itself.
   */
  const chosenClient = () =>
    !props.sandbox && accountPlan.enabled()
      ? props.controls.savedClient(agent().role_id)
      : undefined;
  // ADE-183: the account at its limit in plain words and the reset time, a
  // fact that also describes «Запустить». The core schedules no wait for a
  // start. With a ceiling or a project share that holds new starts (the gate
  // line above) it refuses the start (accounts.md 4.4), and the line says so.
  // Otherwise it promises nothing: the client starts, and an account with
  // usage credits may still work. A role restored at its limit keeps the
  // restore's own line (core-ipc 13).
  const limitNoteId = createUniqueId();
  const limitNote = () => {
    if (props.sandbox) return undefined;
    const next = restoreResetTime(props.terminal.next_check_at);
    if (next) {
      const copy = strings.windowClose;
      const about = restoreLimit()
        ? copy.waiting(
            currentAccountLabel(),
            restoreResetTime(restoreLimit()?.resets_at),
          )
        : copy.limitUnknown(currentAccountLabel(), false);
      return {
        line: `${about}. ${copy.nextCheck(next)}`,
        restore: true,
        limit: false,
        describes: false,
      };
    }
    const wait = props.terminal.waits;
    if (wait && (undatedLimitWait(wait) || heldDispatchWait(wait))) {
      const reset = props.terminal.agent?.limit?.resets_at;
      const letters = props.terminal.unread_mail_count ?? 0;
      const program = props.terminal.agent?.client ?? "codex";
      return {
        line: reset
          ? `${text.limitLine(currentAccountLabel(), reset)} ${strings.waiting.undatedLimit.lettersWaiting}`
          : undatedTabLine(wait, program, letters),
        restore: false,
        limit: true,
        describes: false,
      };
    }
    if (letterWait(wait))
      return {
        line: letterLine(props.terminal),
        restore: false,
        limit: false,
        describes: false,
      };
    const unknownRestore = props.controls
      .restoredRoles()
      .find(
        (entry) =>
          entry.state === "limit_unknown" &&
          entry.terminal_id === props.terminal.id &&
          entry.generation === props.terminal.generation,
      );
    if (unknownRestore && !props.heldTask)
      return {
        line: strings.windowClose.limitUnknown(unknownRestore.account_label),
        restore: true,
        limit: false,
        describes: false,
      };
    // ADE-483: once the limit has reset, the line names what still bars the
    // start, which the button only describes.
    if (restoreLimit())
      return {
        line:
          (limitHolds() || managedFallback() ? undefined : sessionReason()) ??
          restoreLimitReason(),
        restore: true,
        limit: false,
        describes: false,
      };
    const reset = resetWait();
    if (reset) {
      // That the limit refused again is the whole line; any other obstacle follows it.
      const refused = refusedAgain(reset);
      const payer = payerUnknown(reset);
      const line = refused
        ? text.limitRefusedAgain(canGoOn())
        : payer
          ? text.limitPayer(currentAccountLabel(), reset.by_room === true)
          : (reset.by_room ? text.limitRoom : text.limitReset)(
              currentAccountLabel(),
              canGoOn(),
            );
      const why = refused ? undefined : restartObstacle(reset, agent().client);
      const more = payer ?? (why && text.notRestarted(why));
      return {
        line: more ? `${line} ${more}` : line,
        restore: false,
        limit: false,
        describes: false,
      };
    }
    const reached = reachedLimit();
    if (!reached) return undefined;
    const line = text.limitLine(currentAccountLabel(), reached.resetsAt);
    const stopped = props.terminal.state !== "running";
    const more = lineHoldsMove()
      ? text.unsentHoldsMove
      : stopped && gateReason()
        ? text.limitStartRefused
        : undefined;
    return {
      line: more ? `${line} ${more}` : line,
      restore: false,
      limit: true,
      describes: stopped,
    };
  };
  /**
   * The account shortcut opens the move when the session can move now (it keeps
   * the session, accounts.md 5.2); otherwise «Заменить агента», whose
   * account field it focuses.
   */
  const accountPanel = (): "move" | "replace" =>
    moveReason() ? "replace" : "move";
  const replaceAccountId = createUniqueId();
  const replaceLabel = () => replacementLabel(agent().client, props.sandbox);
  /** The actions this opening shows; they change state in it, not place. */
  const [menu, setMenu] = createSignal<{
    resume: boolean;
    /** Why the session could not go on as the menu opened: its line's room. */
    resumeRoom: string;
    newSession: boolean;
    payer: Record<LaunchSession, { account?: string; cost?: string }>;
    /** The previous answer had no extra line. Keep this opening compact. */
    compactPermission: boolean;
  }>();
  const menuOpen = () => menu() !== undefined;
  const canOfferMenuResume = () => {
    const { client, session } = agent();
    return !props.sandbox && (client !== "codex" || session.resumable);
  };
  const menuResumeLabel = () =>
    startsFreshAfterRecovery() ? text.resume : text.restartSession;
  const closeMenu = () => {
    setSetForm(false);
    setMenu(undefined);
  };
  // ADE-485: in a project with a plan the account comes from the core, is said before the press
  // and goes with it, so another one starts nothing.
  const nameOf = (id: string) => accountName(props.controls.accounts(), id);
  const launchClient = (session: LaunchSession) =>
    session === "resume"
      ? agent().session.client
      : (props.controls.savedModel(agent().role_id).client ?? agent().client);
  const accountChange = () => {
    const error = props.controls.roleRefusal("agent.relaunch", agent().role_id);
    return stopped() &&
      error instanceof CoreError &&
      error.payload.details.reason === "account_changed"
      ? error
      : undefined;
  };
  const startRefusal = (session: LaunchSession) => {
    const error = accountChange();
    const attempt = props.controls.attemptedLaunch();
    if (
      !error ||
      attempt?.op !== "agent.relaunch" ||
      attempt.replaces ||
      attempt.args.role_id !== agent().role_id ||
      attempt.args.session !== session
    )
      return undefined;
    // A plan can name a different client for a new session. The refusal
    // still belongs to this press, even if its old preview named another.
    if (session === "new" && accountPlan.enabled()) return error;
    const client = launchClient(session);
    const account = props.controls
      .accounts()
      ?.list()
      .find(({ id }) => id === changedAccount(error));
    return (attempt.args.client && attempt.args.client !== client) ||
      (account && account.client !== client)
      ? undefined
      : error;
  };
  const previewOf = (session: LaunchSession) => {
    const refusal = press.hold(() => startRefusal(session));
    const scope = createMemo(
      () =>
        [
          launchClient(session),
          props.terminal.id,
          props.terminal.generation,
        ] as const,
      { equals: sameStamp },
    );
    const plan = createLaunchPreview({
      actions: props.controls.accounts,
      scope,
      checkCharges: () => menuOpen(),
      args: () =>
        !local() &&
        accountPlan.enabled() &&
        (!props.rosterStart ||
          (!busyReason() && startsResume() === (session === "resume"))) &&
        (session === "new" || !resumeReason())
          ? {
              project_id: props.controls.projectId(),
              role_id: agent().role_id,
              session,
            }
          : undefined,
      version: () => [
        props.controls.accounts()?.list(),
        props.controls.accounts()?.projectRevision(props.controls.projectId()),
        props.terminal.generation,
        props.terminal.state,
        agent().session.verification,
        props.controls.operationError(),
        menuOpen(),
      ],
    });
    const [waiting, setWaiting] = createSignal<() => boolean>();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const readAgain = () => {
      clearTimeout(timer);
      const pending = plan.checkFresh(0);
      setWaiting(() => pending);
      if (pending)
        timer = setTimeout(() => setWaiting(undefined), PAYER_REPLY_MS);
    };
    createEffect(
      () => accountPlan.enabled() && startRefusal(session),
      (refusal) => {
        if (refusal && !plan.currentPreview()) readAgain();
        else setWaiting(undefined);
        return () => clearTimeout(timer);
      },
    );
    const live = () =>
      startRefusal(session) ? plan.currentPreview() : plan.preview();
    const held = press.hold(live);
    return {
      ...plan,
      refusal,
      preview: () => (refusal() ? held() : plan.preview()),
      live,
      readAgain,
      waiting: () => Boolean(waiting()?.()),
    };
  };
  // Read while the tab is open, so the palette and the buttons name it as the menu does.
  const launchPreviews = { new: previewOf("new"), resume: previewOf("resume") };
  const resumeAccount = () =>
    props.terminal.accounts?.find(
      (binding) => binding.client === agent().session.client,
    )?.account_id;
  const thresholdResumeAccount = (session: LaunchSession) =>
    session === "resume"
      ? stoppedThresholdAccount(props.terminal, props.controls, props.sandbox)
      : undefined;
  const resolutionOf = (session: LaunchSession) => {
    const version = createMemo(
      () => [
        props.controls.accounts()?.projectRevision(props.controls.projectId()),
        ...(session === "resume"
          ? [props.terminal.generation, agent().session.id]
          : []),
      ],
      { equals: sameStamp },
    );
    return createLegacyResolution({
      actions: props.controls.accounts,
      request: () =>
        !local() &&
        !props.sandbox &&
        accountPlan.mode() === "none" &&
        (menuOpen() ||
          (stopped() &&
            ((session === "new" && !props.startOnly) ||
              (session === "resume" &&
                !props.startOnly &&
                startsFreshAfterRecovery() &&
                canOfferMenuResume()) ||
              (session === "resume") ===
                (!startsFreshAfterRecovery() &&
                  (Boolean(restoreLimit()) || !sessionReason()))))) &&
        (session === "new" || (!sessionReason() && !limitHolds()))
          ? {
              project_id: props.controls.projectId(),
              role_id: agent().role_id,
              client: launchClient(session),
              account_id: restoreLimit() ? currentAccount() : undefined,
            }
          : undefined,
      session: () => session,
      current: resumeAccount,
      refusal: () =>
        stopped()
          ? startRefusal(session)
          : props.controls.roleRefusal("agent.relaunch", agent().role_id),
      retry: props.controls.launchResolutionRetry,
      version,
    });
  };
  const heldResolutionOf = (session: LaunchSession) => {
    const resolution = resolutionOf(session);
    const live = () => {
      if (!startRefusal(session)) return resolution.shown();
      const retry = resolution.retry();
      // A retry matched the refused request and the new payer. Its binding
      // can differ from the session's old one even on Resume.
      return retry?.next
        ? {
            ...retry.previous,
            resolution: liveResolution(retry.next, props.controls.accounts()),
          }
        : resolution.afterRefusal();
    };
    return {
      shown: press.hold(live),
      live,
      readAgain: resolution.readAgain,
      waiting: resolution.waiting,
      pending: resolution.pending,
      retry: press.hold(resolution.retry),
      liveRetry: resolution.retry,
      fresh: resolution.fresh,
    };
  };
  const resolutions = {
    new: heldResolutionOf("new"),
    resume: heldResolutionOf("resume"),
  };
  // A refusal and its replacement belong to the same press as the account line.
  // If either changed under the pointer, only a fresh press can use the answer.
  const heldStartRefused = press.hold(() => props.startRefused);
  const heldAccountChange = press.hold(accountChange);
  const awaitingAccount = (session: LaunchSession) => {
    const { retry, liveRetry, waiting } = resolutions[session];
    const plan = launchPreviews[session];
    return (
      plan.refusal() !== startRefusal(session) ||
      retry() !== liveRetry() ||
      waiting() ||
      Boolean(retry()?.waiting) ||
      (Boolean(plan.refusal()) &&
        (plan.waiting() || plan.preview() !== plan.live()))
    );
  };
  const reportedAccount = (session: LaunchSession) => {
    if (accountPlan.mode() !== "none") return undefined;
    const retry = resolutions[session].retry();
    if (retry?.waiting || retry?.next) return undefined;
    return changedAccount(launchPreviews[session].refusal());
  };
  const namedAccount = (session: LaunchSession) =>
    launchPreviews[session].refusal()
      ? reportedAccount(session)
      : thresholdResumeAccount(session);
  const firstPayerWait = (session: LaunchSession) => {
    // Plan discovery and the eventual payer read share this launch's deadline.
    const scope = createMemo(
      () =>
        stopped() && !local() && !props.sandbox && props.controls.accounts()
          ? [
              props.controls.client(),
              props.controls.accounts(),
              props.controls.projectId(),
              props.terminal.id,
              props.terminal.generation,
              launchClient(session),
              session === "resume" ? agent().session.id : undefined,
            ]
          : [],
      { equals: sameStamp },
    );
    const [expired, setExpired] = createSignal<ReturnType<typeof scope>>();
    createEffect(scope, (current) => {
      if (!current.length) return;
      const timer = setTimeout(() => setExpired(current), PAYER_REPLY_MS);
      return () => clearTimeout(timer);
    });
    return () => {
      const current = scope();
      if (
        !current.length ||
        expired() === current ||
        thresholdResumeAccount(session) ||
        startRefusal(session)
      )
        return false;
      const mode = accountPlan.mode();
      return (
        mode === "loading" ||
        (mode === "managed" && launchPreviews[session].loading()) ||
        (mode === "none" &&
          !resolutions[session].live() &&
          resolutions[session].pending())
      );
    };
  };
  const waitForNewPayer = firstPayerWait("new");
  const waitForResumePayer = firstPayerWait("resume");
  const waitingForFirstPayer = (session: LaunchSession) =>
    session === "new" ? waitForNewPayer() : waitForResumePayer();
  const sessionResolution = (session: LaunchSession) =>
    startRefusal(session)
      ? resolutions[session].shown()
      : resolutions[session].live();
  const legacyAccount = (session: LaunchSession) =>
    describeResolution(
      sessionResolution(session)?.resolution,
      session,
      props.controls.savedModel(agent().role_id).model,
    );
  const runningCodexResume = (session: LaunchSession) =>
    !local() &&
    !props.sandbox &&
    !stopped() &&
    session === "resume" &&
    agent().session.client === "codex";
  /** Only the palette can open a running Codex question before the preview names an account. */
  const naming = (session: LaunchSession, inPalette = false) =>
    !local() &&
    (stopped()
      ? waitingForFirstPayer(session) ||
        (Boolean(startRefusal(session)) && accountPlan.mode() === "loading")
      : accountPlan.mode() === "loading" ||
        (launchPreviews[session].loading() &&
          !(inPalette && runningCodexResume(session))))
      ? strings.accounts.plan.checking
      : undefined;
  const launchAccount = (session: LaunchSession) => {
    if (local()) return undefined;
    const named = namedAccount(session);
    if (named) return nameOf(named);
    if (accountPlan.mode() === "none") return legacyAccount(session)?.line;
    const shown = launchPreviews[session].preview();
    const line = launchLine(shown, session, currentAccount(), nameOf);
    // A chosen account that cannot start starts nothing.
    const blocked = shown?.choice?.applies && shown.choice.reason;
    const pair =
      session === "new" && !blocked
        ? newSessionPair(launchPreviews[session].currentPreview(), agent())
        : undefined;
    return line && pair
      ? `${line}. ${strings.core.launchAccount.newPair(rosterModel(pair))}`
      : line;
  };
  const shownNow = (
    session: LaunchSession,
    resolution: ShownResolution | undefined,
  ) => {
    const named = namedAccount(session);
    if (named) return { expect_account_id: named };
    return !local() && accountPlan.mode() !== "none"
      ? shownArgs(launchPreviews[session].preview())
      : {
          account_id: restoreLimit() ? currentAccount() : undefined,
          expect_account_id: resolution?.resolution.binding.account_id,
        };
  };
  const confirmationLookup = (
    session: LaunchSession,
    client: ResolveLaunch["client"],
    accountId: string | undefined,
    payerKnown: boolean,
    checkConversation = false,
  ) => {
    // A resume without a registered source must not acquire the launch-order default.
    const id =
      accountId ?? (session === "resume" ? resumeAccount() : undefined);
    const needsCloudAccount =
      client === "antigravity" && !accountId && accountPlan.mode() === "none";
    if (
      props.sandbox ||
      (payerKnown && !needsCloudAccount && !checkConversation) ||
      (!id && (session === "resume" || accountPlan.mode() !== "none"))
    )
      return undefined;
    return {
      session,
      request: {
        client,
        project_id: props.controls.projectId(),
        role_id: agent().role_id,
        ...(!needsCloudAccount && id && { account_id: id }),
      },
    };
  };
  const chargeAccount = (session: LaunchSession) =>
    pressChargeAccount(
      launchPreviews[session].preview(),
      props.controls.accounts()?.list(),
      session === "resume" ? agent().client : undefined,
    );
  /** Restart the role on the account shown at the press, whatever a confirmation takes. */
  const relaunches =
    (
      label: string,
      session: LaunchSession,
      then = (run: () => void) => run(),
      legacyVisible = () => false,
      inPalette = false,
    ) =>
    () => {
      if (props.controls.busy() || naming(session, inPalette)) return;
      if (awaitingAccount(session)) return;
      const explicit = namedAccount(session);
      const resolution =
        !explicit && legacyVisible() ? sessionResolution(session) : undefined;
      const request = (at: RoleTarget): Args<"agent.relaunch"> => ({
        ...at,
        session,
        ...shownNow(session, resolution),
      });
      // An automatic preview can exclude the account this press explicitly names.
      const preview = explicit ? undefined : launchPreviews[session].preview();
      const refusal = refusedBeforePress(preview, agent().role_id);
      const mayConfirmFull = canAskAboutFullLimit(
        props.controls.client(),
        refusal,
      );
      if (refusal && !mayConfirmFull) {
        const args = request(target());
        then(() =>
          props.controls.refuseLaunch(
            agent().role_id,
            {
              op: "agent.relaunch",
              args,
              roster: props.rosterStart ? true : undefined,
            },
            refusal,
          ),
        );
        return;
      }
      const shown = request(target());
      // A current plan can answer that all accounts are full. The ordinary
      // launch asks the core whether it can offer one for confirmation.
      if (
        launchPreviews[session].refusal() &&
        !shown.expect_account_id &&
        !preview
      ) {
        if (accountPlan.enabled()) launchPreviews[session].readAgain();
        else {
          const retry = resolutions[session].retry();
          if (retry)
            props.controls.refreshLaunchResolution(retry.error, retry.previous);
          else resolutions[session].readAgain();
        }
        return;
      }
      const plannedClient = preview?.choice?.applies
        ? preview.choice.client
        : preview?.next?.client;
      const client = plannedClient ?? launchClient(session);
      const accountId = shown.account_id ?? shown.expect_account_id;
      const payerId =
        accountId ?? (session === "resume" ? resumeAccount() : undefined);
      const resolvedPayer = sessionCostAccount(session);
      const costAccount = local()
        ? undefined
        : (props.controls
            .accounts()
            ?.list()
            .find((row) => row.id === payerId && row.client === client) ??
          (resolvedPayer?.client === client &&
          (payerId === undefined || resolvedPayer.id === payerId)
            ? resolvedPayer
            : undefined));
      const expectedAccount =
        !local() && !props.sandbox && props.terminal.state === "running"
          ? (payerId ?? costAccount?.id)
          : undefined;
      const codexResume = runningCodexResume(session);
      const planPayer = codexResume && accountPlan.enabled();
      const legacyPayer =
        codexResume && !planPayer
          ? resolutions.resume.fresh(PAYER_REPLY_MS)
          : undefined;
      const freshPayer =
        legacyPayer?.resolution.binding.account_id === payerId &&
        legacyPayer?.resolution.binding.client === "codex"
          ? legacyPayer.resolution
          : undefined;
      const checkConversation = codexResume && !planPayer && !freshPayer;
      const lookup =
        local() || planPayer
          ? undefined
          : confirmationLookup(
              session,
              client,
              checkConversation ? payerId : accountId,
              Boolean(costAccount),
              checkConversation,
            );
      const account =
        accountPlan.mode() === "none" && !resolution && !explicit
          ? undefined
          : launchAccount(session);
      const checkNamed =
        explicit || (thresholdResumeAccount(session) && accountId);
      const pressCharge = () =>
        checkNamed
          ? namedPressChargeAccount(costAccount)
          : chargeAccount(session);
      then(
        guarded(
          label,
          (at, named, planAccount) => {
            const checking = pressCharge();
            chargeProgress.begin(Boolean(checking), checking);
            const expected =
              explicit ??
              named?.resolution.binding.account_id ??
              planAccount ??
              expectedAccount;
            props.controls.relaunch(
              {
                ...shown,
                ...at,
                ...(expected && { expect_account_id: expected }),
              },
              props.rosterStart ? true : undefined,
              undefined,
              explicit ? undefined : (named ?? resolution),
              checkNamed ? checking?.id : undefined,
            );
          },
          undefined,
          account,
          accountCostHint(costAccount) ??
            (!lookup && !costAccount && !local() && !props.sandbox
              ? strings.core.launchAccount.maybePaidStart
              : undefined),
          () => Boolean(pressCharge()),
          local() ? undefined : (payerId ?? costAccount?.id),
          lookup,
          codexResume
            ? planPayer
              ? {
                  source: "plan",
                  awaiting: launchPreviews.resume.checkFresh(PAYER_REPLY_MS),
                }
              : freshPayer
                ? { source: "recent", paidElsewhere: freshPayer.paid_elsewhere }
                : { source: "resolve" }
            : undefined,
        ),
      );
    };
  /** The limit has reset and the agent stands (recovery.md, ADE-484). */
  const resetWait = () => {
    const { waits } = props.terminal;
    return waits?.reason === "limit_reset" ? waits : undefined;
  };
  /** What «Resume» needs, in a client that takes the line; a dialogue is written to. */
  const canGoOn = () =>
    sessionReason() === undefined &&
    (agent().client === "claude_code" || agent().client === "codex") &&
    !agent().notes.includes("managed_dialogue");
  const goOnAnswer = createAnswerView(
    () => props.controls.goOnRefusal(agent().role_id),
    () => props.controls.action.running(),
    { marked: true },
  );
  const packageAnswer = createAnswerView(
    () =>
      props.controls.managedLaunchFor(props.terminal) &&
      props.controls.roleRefusal("agent.relaunch", agent().role_id),
    () => props.controls.action.running(),
  );
  /** Bound to the wait it was pressed for: the core refuses it once that is over. */
  const goOn = () => {
    const wait = resetWait();
    if (!wait) return;
    guarded(
      text.goOn,
      (at) => {
        goOnAnswer.pressed();
        props.controls.mutateRole("agent.relaunch", {
          ...at,
          session: "resume",
          go_on: wait.id,
        });
      },
      text.goOnWarning,
    )();
  };
  // ADE-483: a reason of the item's own stands under it where the opening
  // left room for it, else above the items, which must not move.
  const resumeOwn = () => {
    const why = sessionReason();
    return why && why.length <= (menu()?.resumeRoom.length ?? 0)
      ? why
      : undefined;
  };
  /** Said once above the items: what the role waits for, for all of them. */
  const menuLine = () => {
    const kind = busyWith();
    if (kind) return text.menuBusy[kind];
    return menu()?.resume && !resumeOwn() ? sessionReason() : undefined;
  };
  const menuLineId = createUniqueId();
  const busyLineId = () => (busyWith() ? menuLineId : undefined);
  const menuId = createUniqueId();
  let actionsBox: HTMLDivElement | undefined;
  let menuButton: HTMLButtonElement | undefined;
  let menuPanel: HTMLDivElement | undefined;
  let optionsPanel: HTMLDivElement | undefined;
  let setButton: HTMLButtonElement | undefined;
  let optionsAnchor: HTMLElement | undefined;
  const closeOptions = (restoreFocus = true) => {
    replaceDraft.close(replaceForm());
    setPanel(undefined);
    setPending(undefined);
    if (restoreFocus)
      (optionsAnchor?.isConnected ? optionsAnchor : menuButton)?.focus();
  };
  createEffect(
    () => panel() === "compaction" && !canEditCompaction(),
    (unavailable) => {
      if (unavailable) closeOptions(props.visible !== false);
    },
  );
  /** Focuses the field with `id`, else the options' first field. */
  const focusOptions = (id?: string) => {
    onSettled(() =>
      focusQuietly(
        id
          ? document.getElementById(id)
          : optionsForm?.querySelector<HTMLElement>('[role="combobox"]'),
      ),
    );
  };
  const toggleOptions = (
    kind: NonNullable<ReturnType<typeof panel>>,
    field?: string,
    anchor: HTMLElement | undefined = menuButton,
  ) => {
    if (panel() === kind) {
      closeOptions();
      return;
    }
    // A window that gives its place to another takes its question with it.
    if (panel()) setPending(undefined);
    optionsAnchor = anchor;
    if (kind === "move") setMoveTo("");
    if (kind === "replace") replaceDraft.open(replaceForm());
    else replaceDraft.close(replaceForm());
    setPanel(kind);
    if (kind === "replace" || kind === "move") {
      props.controls.clearHandoverError(agent().role_id);
      focusOptions(field);
    }
    if (kind === "language" || kind === "permission" || kind === "client")
      onSettled(() =>
        focusQuietly(
          optionsPanel?.querySelector<HTMLElement>('[role="combobox"]'),
        ),
      );
  };
  /** «Заменить»: the session continued, or a new one with the pack. */
  const [replacementSandbox, setReplacementSandbox] =
    replaceDraft.profile.sandbox;
  const saved = () => props.controls.savedProfile(agent().role_id);
  const showLanguage = () => {
    const key = props.controls
      .projectRoles()
      ?.find(({ id }) => id === agent().role_id)?.key;
    const set =
      control()?.set ?? (key === "pm" || key === "agent" ? key : undefined);
    return speaksWithOwner(set, agent().notes.includes("managed_dialogue"));
  };
  const languageNote = () => savedLanguageNote(agent(), saved().language);
  const permissionNote = () => savedPermissionNote(agent(), saved());
  const clientDecides = () =>
    !props.sandbox && saved().permission === "default";
  // ADE-550: what «Как у агента» means for the role's next start.
  const promptArgs = () => ({
    client: agent().client,
    project_id: props.controls.projectId(),
    role_id: agent().role_id,
  });
  const readClientPrompts = createClientPrompts({
    client: props.controls.client,
    args: () =>
      clientDecides() && (menuOpen() || panel() === "permission")
        ? promptArgs()
        : undefined,
  });
  const clientPrompts = press.hold(readClientPrompts);
  const permissionHint = (line: string | undefined) =>
    [
      permissionName(saved().permission),
      permissionNote(),
      runningTrustNote(
        props.terminal,
        agent(),
        saved().permission,
        props.controls.folderTrustOff(),
      ),
      line,
    ]
      .filter(Boolean)
      .join(". ");
  const [replacementLanguage, setReplacementLanguage] =
    replaceDraft.profile.language;
  const [replacementPermission, setReplacementPermission] =
    replaceDraft.profile.permission;
  const linkedCheckout = () =>
    props.controls
      .worktrees()
      .some((tree) => tree.id === props.terminal.worktree_id);
  const replaceSandboxBlock = () => {
    if (props.sandbox) return undefined;
    const mode =
      replacementSandbox() ?? props.controls.savedSandbox(agent().role_id);
    if (mode !== "worktree") return undefined;
    const capability = props.controls.worktreeSandbox();
    if (!capability?.available)
      return (
        sandboxReason(capability?.reason) ?? strings.worktreeSandbox.unavailable
      );
    if (!linkedCheckout()) return strings.worktreeSandbox.sessionCheckout;
  };
  /** The other header's form keeps its press. */
  const releasePress = () =>
    props.controls.setPressedForms((held) =>
      held.filter((pressed) => pressed.header !== heading),
    );
  const pressIn = (form: "replace" | "move" | "setting") => {
    const roleId = agent().role_id;
    props.controls.setPressedForms((held) => [
      // The same form of the other header has lost its refusal to this press.
      ...held.filter(
        (pressed) => pressed.header !== heading && pressed.form !== form,
      ),
      { header: heading, roleId, form },
    ]);
  };
  /** The session continued from the form, which closes when the core takes it. */
  const goOnInForm = (
    args: Args<"agent.relaunch">,
    resolution?: ShownResolution,
  ) => {
    pressIn("replace");
    props.controls.mutateRole(
      "agent.relaunch",
      args,
      (result) => {
        if (result.move) props.controls.setMoved(result.move);
        if (replacing()) closeOptions();
      },
      () => {
        if (replacing()) focusOptions();
      },
      true,
      undefined,
      undefined,
      resolution,
    );
  };
  /** The kind of press the open window takes. */
  const windowForm = () => {
    switch (panel()) {
      case "replace":
        return "replace";
      case "move":
        return "move";
      case "sandbox":
      case "language":
      case "permission":
      case "client":
        return "setting";
    }
  };
  /** A change that a setting's window saves at once. */
  const saveInWindow = (save: () => void) => {
    pressIn("setting");
    save();
  };
  const pressedIn = (form: "replace" | "move" | "setting") => {
    const pressed = props.controls
      .pressedForms()
      .find((held) => held.header === heading);
    return (
      windowForm() === form &&
      pressed?.form === form &&
      pressed.roleId === agent().role_id
    );
  };
  const pressedForm = () => pressedIn("replace");
  const [pressedPack, setPressedPack] = createSignal<{ previous?: string }>();
  // What a closed window said, the page says.
  createEffect(panel, (open) =>
    open
      ? () => {
          setPressedPack(undefined);
          releasePress();
          setRestarted((place) => place && "page");
        }
      : undefined,
  );
  /** ADE-746: why the last press of the open move or setting window changed nothing. */
  const windowRefusal = press.hold(() => {
    const refused = props.controls.refusedWindow();
    return refused && pressedIn(refused.form) ? refused.error : undefined;
  });
  const windowAnswer = createAnswerView(
    windowRefusal,
    () => props.controls.action.running(),
    { error: () => props.controls.refusedWindow()?.error },
  );
  /** That refusal, inside its window. */
  const refusedHere = () => (
    <Show when={windowRefusal()}>
      {(error) => (
        <div class="role-options-refusal" onKeyDown={keepInDialog}>
          <StartError
            controls={props.controls}
            error={error()}
            texts={moveErrorText}
            place={windowAnswer.place}
          />
        </div>
      )}
    </Show>
  );
  const restartedHere = () => (
    <Show when={restarted() === "window"}>
      <p class="role-tab-notice" role="status">
        {text.restartedMeanwhile}
      </p>
    </Show>
  );
  createEffect(
    () => ({
      pack: pressedPack(),
      current: roleHandover()?.id,
      error: props.controls.handoverError(agent().role_id),
    }),
    ({ pack, current, error }) => {
      if (!pack || !replacing()) return;
      // The handover can be admitted minutes before the request finishes.
      if (current && current !== pack.previous) closeOptions();
      else if (error) {
        setPressedPack(undefined);
        const full =
          error instanceof CoreError &&
          !error.payload.admitted &&
          error.payload.details.reason === "vendor_limit_reached";
        if (!changedAccount(error) && !full) closeOptions();
      }
    },
  );
  const savingSetting = () =>
    pressedIn("setting") && props.controls.action.running();
  const replace = (request: HandoverSubmit) => {
    const sandbox = replacementSandbox();
    if (replaceSandboxBlock()) return;
    if (!props.sandbox && sandbox)
      request = { ...request, args: { ...request.args, sandbox } };
    if (!props.sandbox)
      request = {
        ...request,
        args: {
          ...request.args,
          ...profilePatch(request.args.client ?? agent().client, saved(), {
            language: showLanguage() ? replacementLanguage() : undefined,
            permission: replacementPermission(),
          }),
        },
      };
    const send = (
      at: RoleTarget,
      named?: ShownResolution,
      expectedAccount?: string,
    ) => {
      const args = { ...request.args, ...at };
      const expected = named?.resolution.binding.account_id ?? expectedAccount;
      if (expected) args.expect_account_id = expected;
      const resolution = named ?? request.resolution;
      if (request.pack) {
        setReplaced(at.expect_generation);
        const pack =
          resolution || args.account_id
            ? { previous: roleHandover()?.id }
            : undefined;
        props.controls.runHandover(agent().role_id, "agent.relaunch", args, {
          resolution,
          onDone: () => {
            if (pack && pressedPack() === pack && replacing()) closeOptions();
          },
        });
        if (pack) {
          pressIn("replace");
          setPressedPack(pack);
        } else if (replacing()) closeOptions();
        return;
      }
      goOnInForm(args, resolution);
    };
    setRestarted(undefined);
    const mayConfirmFull =
      !request.pack &&
      canAskAboutFullLimit(props.controls.client(), request.refusal);
    if (request.refusal && !mayConfirmFull) {
      const args = { ...request.args, ...target() };
      setReplaced(args.expect_generation);
      pressIn("replace");
      props.controls.refuseLaunch(
        agent().role_id,
        { op: "agent.relaunch", args, replaces: true },
        request.refusal,
      );
      return;
    }
    const session = request.args.session;
    const accountId = request.args.account_id ?? request.args.expect_account_id;
    const payerId =
      accountId ?? (session === "resume" ? resumeAccount() : undefined);
    const expectedAccount =
      request.args.local || props.sandbox || request.args.account_id
        ? undefined
        : payerId;
    if (request.interrupts) {
      const client =
        request.args.client ??
        (session === "resume" ? agent().session.client : agent().client);
      const known = Boolean(
        request.resolution ||
        request.accountCost ||
        props.controls
          .accounts()
          ?.list()
          .some((row) => row.id === payerId && row.client === client),
      );
      const lookup = request.args.local
        ? undefined
        : confirmationLookup(session, client, accountId, known);
      guarded(
        strings.handover.submit,
        (at, named) => send(at, named, expectedAccount),
        undefined,
        request.accountLine,
        request.accountCost ??
          (!lookup && !known && !request.args.local && !props.sandbox
            ? strings.core.launchAccount.maybePaidStart
            : undefined),
        undefined,
        payerId,
        lookup,
      )();
    } else send(target(), undefined, expectedAccount);
  };
  const openMenu = () => {
    // After an unreadable handover, Start uses a new session. The menu
    // still offers explicit Resume if the saved binding allows it.
    const stopped = lead() === "start" && props.terminal.state !== "starting";
    const resume =
      (!stopped || startsFreshAfterRecovery()) && canOfferMenuResume();
    const continues =
      Boolean(restoreLimit()) || (!props.sandbox && !sessionReason());
    const previous = readClientPrompts.last(promptArgs());
    setMenu({
      resume,
      resumeRoom: (resume && sessionReason()) || "",
      newSession:
        (!stopped || (continues && !startsFreshAfterRecovery())) &&
        !managedFallback(),
      payer: { resume: menuPayerRoom("resume"), new: menuPayerRoom("new") },
      compactPermission: Boolean(
        previous && !clientPromptsLine(previous.prompts, agent().client),
      ),
    });
  };
  const toggleMenu = () => {
    if (optionsOpen()) {
      closeOptions();
      return;
    }
    if (menuOpen()) {
      closeMenu();
      return;
    }
    openMenu();
  };
  const moveChoiceInMenu = press.hold(() => {
    if (
      !menuOpen() ||
      props.sandbox ||
      (!atMoveLimit(props.terminal) && !reachedLimit())
    )
      return undefined;
    return { blocked: moveBlock() };
  });
  // The line above the actions comes and goes in an open menu; the actions
  // stay where they are, under the pointer too.
  let rowsAt: number | undefined;
  let menuScroll = { at: 0, forLine: 0 };
  createEffect(
    () => (menuOpen() ? (menuLine() ?? "") : undefined),
    (line) => {
      const first = menuPanel?.querySelector(".role-menu-group");
      if (line === undefined || !menuPanel || !first) {
        rowsAt = undefined;
        return;
      }
      const at =
        first.getBoundingClientRect().top -
        menuPanel.getBoundingClientRect().top +
        menuPanel.scrollTop;
      if (rowsAt === undefined)
        menuScroll = { at: menuPanel.scrollTop, forLine: 0 };
      else if (at !== rowsAt) growAbove(menuPanel, at - rowsAt, menuScroll);
      rowsAt = at;
    },
  );
  placeUnder(
    menuOpen,
    () => menuButton,
    () => menuPanel,
    {
      fixedWhileOpen: true,
      expanded: setForm,
      cutRow: ".role-tab-action > button",
    },
  );
  placeUnder(
    optionsOpen,
    // A form that comes back with the header has no button that opened it.
    () => optionsAnchor ?? menuButton,
    () => optionsPanel,
    {
      // A refusal makes a small window higher: it takes the room it needs, buttons included.
      // The replacement form keeps its place and gives the line a row of its own.
      expanded: () => {
        if (!windowRefusal() && (restarted() !== "window" || replacing()))
          return false;
        // The question of the next press stands under it, and the window is placed anew for both.
        pending();
        return true;
      },
    },
  );
  // The keyboard shortens the replacement's fields: the one being typed in
  // comes back into view. Only in the phone's sheet: a desktop window dragged
  // by its edge leaves the form where it is.
  createEffect(replacing, (open) =>
    open
      ? aboveKeyboard(
          () => optionsPanel,
          () => {
            const field = document.activeElement;
            if (
              window.matchMedia(PHONE_QUERY).matches &&
              optionsPanel?.contains(field) &&
              field?.matches(
                'textarea, input:not([type="radio"], [type="checkbox"])',
              )
            )
              field.scrollIntoView({ block: "nearest" });
          },
        )
      : undefined,
  );

  createEffect(
    () => props.visible !== false && optionsOpen(),
    (open) => {
      if (!open) return;
      const outside = (event: PointerEvent) => {
        if (
          replacing() &&
          props.visible !== undefined &&
          event.target instanceof Element &&
          event.target.closest('.project-tabs [role="tab"]')
        )
          return;
        if (
          event.target instanceof Node &&
          !menuButton?.contains(event.target) &&
          !optionsAnchor?.contains(event.target) &&
          !optionsPanel?.contains(event.target)
        )
          closeOptions(false);
      };
      document.addEventListener("pointerdown", outside);
      return () => document.removeEventListener("pointerdown", outside);
    },
  );

  createEffect(menuOpen, (open) => {
    if (!open) return;
    const away = (event: PointerEvent) => {
      if (
        event.target instanceof Node &&
        !menuButton?.contains(event.target) &&
        !menuPanel?.contains(event.target)
      )
        closeMenu();
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  });
  const closeThen = (run: () => void) => () => {
    closeMenu();
    run();
  };
  const askRemoval = () => {
    setRemoving(true);
    onSettled(() =>
      focusQuietly(
        section?.querySelector<HTMLElement>(".role-tab-remove button"),
      ),
    );
  };
  const managedStart = () => {
    const launch = props.controls.managedLaunchFor(
      props.terminal,
      props.rosterStart ? true : undefined,
    );
    return launch?.state === "preparing" ? undefined : launch;
  };
  /** After the Dialogue has refused, «Запустить» starts the agent in its terminal. */
  const managedFallback = () => managedStart()?.run;
  const primaryStartsFresh = () =>
    startsFreshAfterRecovery() &&
    (managedStart()?.session ?? startSession()) === "new";
  const managedNoteId = createUniqueId();
  /** The account «Запустить» of a stopped agent starts on. */
  const startAccount = () =>
    stopped() && !managedFallback()
      ? (naming(startSession()) ?? launchAccount(startSession()))
      : undefined;
  /**
   * The line of the next start says it, so the plan's own row about no account does not. Beside a
   * line about the chosen account's limit the row stays: only it names the reset.
   */
  const noRoomSaid = () => {
    const plan = accountPlan.preview.result();
    return (
      startAccount() !== undefined &&
      saysNoRoom(launchPreviews[startSession()].preview()) &&
      !!plan &&
      (plan.slowed_from !== undefined || endsWithReset(plan))
    );
  };
  /**
   * One press has one answer. While the line above names the account «Запустить» starts on, or is
   * about to, the plan's row of the next account is left out, whichever it names. When the chosen
   * account cannot start, the row says what a start by the plan would take.
   */
  const nextSaid = () => {
    if (startAccount() === undefined) return false;
    if (naming(startSession())) return true;
    const shown = launchPreviews[startSession()].preview();
    const cannotStart = shown?.choice?.applies && shown.choice.reason;
    return shownAccount(shown) !== undefined && !cannotStart;
  };
  /** Why «Запустить» cannot start now. */
  const startReason = () =>
    (startSession() === "resume" ? resumeReason() : busyReason()) ??
    naming(startSession());
  const startProgress = () => {
    const launch = props.controls.attemptedLaunch();
    return (
      launch?.op === "agent.relaunch" &&
      (!props.startOnly || (props.rosterStart && launch.roster)) &&
      props.controls.action.running() &&
      props.controls.activity() === "startingRole" &&
      !props.controls.awaitingFullLimit() &&
      launch.args.role_id === agent().role_id
    );
  };
  /** In the list of all projects too, where the row's button is this header's only part. */
  const startChecksCharges = () =>
    chargeProgress.active() &&
    (startProgress() || Boolean(props.startOnly && !props.rosterStart));
  const startHint = () =>
    startProgress() ||
    startChecksCharges() ||
    (heldStartRefused() &&
      !paletteSession() &&
      (!heldAccountChange() ||
        (launchPreviews[startSession()].refusal() &&
          accountPlan.mode() === "none" &&
          !resolutions[startSession()].shown() &&
          !reportedAccount(startSession()))))
      ? undefined
      : startAccount();
  const shownForResume = () =>
    startSession() === "resume" && Boolean(startHint());
  const sessionCostAccount = (session: LaunchSession) => {
    const named = namedAccount(session);
    if (named) {
      return props.controls
        .accounts()
        ?.list()
        .find(
          ({ id, client }) => id === named && client === launchClient(session),
        );
    }
    const role = props.controls.savedModel(agent().role_id);
    if (accountPlan.mode() === "none") {
      const resolved = resolutionCostAccount(
        sessionResolution(session)?.resolution,
        role.model,
      );
      if (resolved || stopped() || session !== "resume") return resolved;
      return props.controls
        .accounts()
        ?.list()
        .find(
          ({ id, client }) =>
            id === resumeAccount() && client === launchClient(session),
        );
    }
    return launchCostAccount(
      launchPreviews[session].preview(),
      { client: role.client ?? agent().client, model: role.model },
      props.controls.accounts()?.list(),
    );
  };
  const payerWarning = (session: LaunchSession) => {
    if (session !== "resume") return undefined;
    const payer =
      accountPlan.mode() === "none"
        ? sessionResolution("resume")?.resolution.paid_elsewhere
        : launchPreviews.resume.preview()?.paid_elsewhere;
    return conversationPayerWarning(payer, sessionCostAccount(session), {
      client: agent().session.client,
      resume: true,
    });
  };
  const sessionCost = (session: LaunchSession) =>
    [payerWarning(session), accountCostHint(sessionCostAccount(session))]
      .filter(Boolean)
      .join(" ") || undefined;
  const stoppedCost = (session: LaunchSession) => {
    if (local() || props.sandbox || naming(session) || awaitingAccount(session))
      return undefined;
    const known = sessionCost(session);
    if (known) return known;
    const answered =
      accountPlan.mode() === "none"
        ? sessionResolution(session)
        : launchPreviews[session].preview();
    return !answered && !namedAccount(session)
      ? strings.core.launchAccount.maybePaidStart
      : undefined;
  };
  const startCostId = createUniqueId();
  const hidesCardCost = () =>
    !stopped() ||
    startProgress() ||
    startChecksCharges() ||
    (heldStartRefused() && !paletteSession() && !startHint()) ||
    Boolean(managedFallback());
  const cardCost = () =>
    hidesCardCost() || startReason() ? undefined : stoppedCost(startSession());
  const cost = useChargeNotice(
    startCostId,
    () =>
      payerWarning(startSession())
        ? undefined
        : sessionCostAccount(startSession()),
    cardCost,
  );
  const startCost = cost.visible;
  const stoppedInMenu = () => stopped() && props.terminal.state !== "starting";
  const runningMenuCost = (session: LaunchSession) =>
    !naming(session) && launchAccount(session)
      ? sessionCost(session)
      : undefined;
  // Reserve the fallback during a stopped lookup. A different line waits
  // for a new opening or is disclosed on the stopped card.
  const menuPayerRoom = (session: LaunchSession) => ({
    account: naming(session) ?? launchAccount(session),
    cost:
      (stoppedInMenu() ? stoppedCost(session) : runningMenuCost(session)) ??
      (stoppedInMenu() && (naming(session) || awaitingAccount(session))
        ? strings.core.launchAccount.maybePaidStart
        : undefined),
  });
  const menuPayerId = (session: LaunchSession) =>
    namedAccount(session) ??
    (accountPlan.mode() === "none"
      ? sessionResolution(session)?.resolution.binding.account_id
      : shownAccount(launchPreviews[session].preview()));
  const holdRunningMenuPayer = (session: LaunchSession) =>
    press.hold(() => ({
      account: naming(session) ?? launchAccount(session),
      payer: menuPayerId(session),
      cost: runningMenuCost(session),
    }));
  const runningMenuPayer = {
    resume: holdRunningMenuPayer("resume"),
    new: holdRunningMenuPayer("new"),
  };
  const menuStartUnavailable = (session: LaunchSession) =>
    awaitingAccount(session) ||
    Boolean(
      (session === "resume" ? resumeReason() : busyReason()) ?? naming(session),
    );
  const menuStartHint = (session: LaunchSession) => {
    if (session === "resume") {
      const own = resumeOwn();
      if (own || resumeReason()) return own;
    }
    if (!stoppedInMenu()) return runningMenuPayer[session]().account;
    const line = naming(session) ?? launchAccount(session);
    return line === menu()?.payer[session].account ? line : undefined;
  };
  const menuCost = (session: LaunchSession) => {
    if (menuStartUnavailable(session) || (session === "resume" && resumeOwn()))
      return undefined;
    if (!stoppedInMenu()) return runningMenuPayer[session]().cost;
    const line = stoppedCost(session);
    return line === menu()?.payer[session].cost ? line : undefined;
  };
  // A late cost shown while running keeps its room through the stop.
  const keepMenuCostRoom = (session: LaunchSession) => {
    const kept = createMemo<{
      opening: ReturnType<typeof menu>;
      cost: string | undefined;
    }>((previous) => {
      const opening = menu();
      const room =
        opening === previous?.opening
          ? previous?.cost
          : opening?.payer[session].cost;
      const cost = opening ? menuCost(session) : undefined;
      return {
        opening,
        cost: (cost?.length ?? 0) > (room?.length ?? 0) ? cost : room,
      };
    });
    return () => kept().cost;
  };
  const resumeMenuCostRoom = keepMenuCostRoom("resume");
  const newMenuCostRoom = keepMenuCostRoom("new");
  const startTerms = (session: LaunchSession) => {
    // Capture the payer and charge at activation without freezing the card's text.
    const resolution = resolutions[session].live();
    const preview = launchPreviews[session].live();
    const account = namedAccount(session);
    const charge = sessionCostAccount(session);
    return [
      props.controls.client(),
      agent().role_id,
      props.terminal.generation,
      session,
      launchClient(session),
      startRefusal(session),
      naming(session),
      awaitingAccount(session),
      account,
      resolution?.resolution.binding.account_id,
      resolution?.resolution.account.label,
      resolution?.resolution.paid_elsewhere,
      shownAccount(preview),
      preview?.choice?.reason,
      charge?.label,
      charge?.overage,
      charge?.antigravity_google_cloud,
      stoppedCost(session),
    ] as const;
  };
  const pressedNewTerms = press.hold(() => startTerms("new"));
  const pressedResumeTerms = press.hold(() => startTerms("resume"));
  const sameStartPress = (session: LaunchSession) =>
    sameStamp(
      session === "new" ? pressedNewTerms() : pressedResumeTerms(),
      startTerms(session),
    );
  const menuStartTarget = (session: LaunchSession) =>
    [
      menu(),
      props.controls.client(),
      props.controls.projectId(),
      props.terminal.id,
      agent().role_id,
      props.terminal.generation,
      session === "resume" ? agent().session.id : undefined,
    ] as const;
  const menuPress = press.hold(() => ({
    opening: menu(),
    running: !stopped(),
  }));
  const menuStartSnapshot = (
    session: LaunchSession,
    button: EventTarget | null,
  ) => ({
    button,
    session,
    target: menuStartTarget(session),
    running: !stopped(),
    account: menuStartHint(session),
    payer: runningMenuPayer[session]().payer,
    cost: menuCost(session),
    terms: startTerms(session),
  });
  let pressedMenuStart:
    | (ReturnType<typeof menuStartSnapshot> & {
        press: ReturnType<typeof menuPress>;
      })
    | undefined;
  const beginMenuStart = (
    session: LaunchSession,
    event: PointerEvent | KeyboardEvent,
  ) => {
    const key = "key" in event;
    if (
      key
        ? event.repeat || (event.key !== "Enter" && event.key !== " ")
        : event.button !== 0
    )
      return;
    const snapshot = menuStartSnapshot(session, event.currentTarget);
    if (key) press.key(event);
    else press.begin(event);
    pressedMenuStart = { ...snapshot, press: menuPress() };
  };
  const [startButton, setStartButton] = createSignal<HTMLButtonElement>();
  const startAccountId = createUniqueId();
  const checkStartCharges = () => {
    if (!startCost() || !props.controls.accounts()) return undefined;
    const account = sessionCostAccount(startSession());
    return account && canCheckUnknownCharges(account) ? account.id : undefined;
  };
  const [checkingCharges, setCheckingCharges] = createSignal<string>();
  let chargesOpener: HTMLButtonElement | undefined;
  const openCharges = (button: HTMLButtonElement, accountId: string) => {
    chargesOpener = button;
    setCheckingCharges(accountId);
  };
  const checkChargesAction = () => (
    <Show when={!moveNotice() ? checkStartCharges() : undefined}>
      {(id) => (
        <button
          type="button"
          class={[
            "ov-button",
            { "roster-charge-check": Boolean(props.rosterStart) },
          ]}
          aria-haspopup="dialog"
          onClick={({ currentTarget }) => openCharges(currentTarget, id())}
        >
          {strings.accounts.extraCharges.check}
        </button>
      )}
    </Show>
  );
  const chargesDialog = () => (
    <Show when={checkingCharges() ? props.controls.accounts() : undefined}>
      {(actions) => (
        <ExtraChargesDialog
          actions={actions()}
          accountId={checkingCharges()}
          onClose={() => {
            setCheckingCharges(undefined);
            onSettled(() =>
              (chargesOpener?.isConnected ? chargesOpener : section)?.focus({
                preventScroll: true,
              }),
            );
          }}
        />
      )}
    </Show>
  );
  const startDescription = (includeAccount = true) =>
    [
      limitNote()?.describes ? limitNoteId : undefined,
      managedFallback() ? managedNoteId : undefined,
      includeAccount && startHint() ? startAccountId : undefined,
      includeAccount ? cost.descriptionId() : undefined,
    ]
      .filter(Boolean)
      .join(" ") || undefined;
  const startActionReason = () => {
    if (managedFallback()) return undefined;
    return props.startOnly
      ? startReason()
      : startSession() === "resume"
        ? resumeReason()
        : busyReason();
  };
  const startActionUnavailable = () => {
    return (
      !managedFallback() &&
      Boolean(naming(startSession()) || awaitingAccount(startSession()))
    );
  };
  const startActionProps = (): Parameters<typeof RoleAction>[0] => ({
    get label() {
      if (startChecksCharges())
        return strings.core.launchAccount.checkingCharges;
      if (primaryStartsFresh()) return text.startFreshAfterRecovery;
      const session = managedStart()?.session ?? startSession();
      if (thresholdResumeAccount(session)) return text.resume;
      if (paletteSession()) return startSessionLabel(session);
      return props.startOnly && !props.rosterStart
        ? startSessionLabel(session)
        : text.start;
    },
    freshEnter: true,
    singleClick: true,
    buttonRef: setStartButton,
    get accessibleName() {
      return props.rosterStart?.(primaryStartsFresh());
    },
    icon: <PlayIcon />,
    get hint() {
      return props.startOnly ? startHint() : undefined;
    },
    get hintNote() {
      return props.startOnly ? startCost() : undefined;
    },
    get hintNoteId() {
      return props.startOnly ? startCostId : undefined;
    },
    get reason() {
      return startActionReason();
    },
    get hideReason() {
      return (
        (startProgress() || startChecksCharges()) && startReason() === text.busy
      );
    },
    get keepFocus() {
      return (
        Boolean(naming(startSession())) ||
        awaitingAccount(startSession()) ||
        (busyWith() === "busy" &&
          (Boolean(props.rosterStart) || startProgress()))
      );
    },
    get unavailable() {
      return startActionUnavailable();
    },
    get describedBy() {
      return props.startOnly
        ? startCost()
          ? undefined
          : cost.descriptionId()
        : startDescription();
    },
    get showReason() {
      return props.startOnly;
    },
    onPointerDown: press.begin,
    onKeyDown: press.key,
    run: () => {
      if (blurredPress()) return;
      closeMenu();
      const fallback = managedFallback();
      if (fallback) {
        fallback();
        return;
      }
      const session = startSession();
      if (session !== readStartSession() || !sameStartPress(session)) return;
      relaunches(startSessionLabel(session), session, undefined, () =>
        Boolean(startHint()),
      )();
    },
    primary: true,
    // Nothing calls for a start of an agent that has handed its work in.
    get settled() {
      return Boolean(handedIn(props.terminal, recovery()));
    },
    compact: true,
  });
  const startLine = () => ({
    action: startActionProps(),
    primaryStartsFresh,
    checkCharges: () => (
      <>
        {checkChargesAction()}
        {chargesDialog()}
      </>
    ),
    selectedAccount() {
      const line = startHint();
      if (!line || startReason()) return undefined;
      const session = startSession();
      const choice = launchPreviews[session].preview()?.choice;
      if (choice?.applies && choice.reason) return undefined;
      const shown = shownNow(session, resolutions[session].shown());
      const id =
        ("account_id" in shown ? shown.account_id : undefined) ??
        shown.expect_account_id;
      return id ? { id, line } : undefined;
    },
    hasChargeDisclosure() {
      return Boolean(startCost());
    },
  });
  if (props.startOnly) return { startLine };
  const launchNotes = () => (
    <>
      <Show when={startHint()}>
        {(line) => (
          <p
            id={startAccountId}
            class="role-tab-notice"
            data-launch-account={
              !naming(startSession())
                ? ""
                : accountPlan.mode() !== "none"
                  ? "provisional"
                  : undefined
            }
          >
            {line()}
          </p>
        )}
      </Show>
      <Show when={startCost()}>
        {(line) => (
          <p id={startCostId} class="role-tab-notice role-launch-cost">
            {line()}
          </p>
        )}
      </Show>
      {checkChargesAction()}
    </>
  );
  const startAction = () => <RoleAction {...startActionProps()} />;
  const stoppedRefusalId = () =>
    props.terminal.state === "exited" || props.terminal.state === "lost"
      ? props.terminal.refused_starts?.find((line) => !line.new_role)
          ?.refusal_id
      : undefined;
  const [refusalStart, setRefusalStart] = createSignal<{
    id: string;
    mount: HTMLDivElement;
  }>();
  const startMount = () => {
    const placement = refusalStart();
    return placement && placement.id === stoppedRefusalId()
      ? placement.mount
      : props.stoppedStartMount;
  };
  // «Выбрать другой аккаунт» of a refused start opens the list of accounts.
  createEffect(
    () => props.controls.accountAsked() === agent().role_id,
    (asked) => {
      if (!asked) return;
      props.controls.askAccount(undefined);
      if (replacing()) focusOptions(replaceAccountId);
      else toggleOptions("replace", replaceAccountId);
    },
  );
  const changeAccount = (
    event: MouseEvent & { currentTarget: HTMLButtonElement },
  ) => {
    closeMenu();
    const kind = accountPanel();
    toggleOptions(
      kind,
      kind === "replace" ? replaceAccountId : undefined,
      event.currentTarget,
    );
  };
  const stopLabel = () =>
    props.terminal.return_stop_pending ? text.stopNow : text.stop;
  const stopAgent = () =>
    guarded(stopLabel(), (at) =>
      props.controls.mutateRole("agent.stop", {
        ...at,
        ...(props.terminal.return_stop_pending ? { stop_now: true } : {}),
      }),
    )();
  const stopAction = () => (
    <RoleAction
      label={stopLabel()}
      reason={stopReason()}
      icon={<StopIcon class="role-action-short-icon" />}
      run={closeThen(stopAgent)}
      compact
    />
  );

  const freshNote = () => {
    const last = recovery()?.last;
    return last?.replacement_generation === props.terminal.generation
      ? freshRecoveryNote(last)
      : undefined;
  };
  const restoreNote = () => (
    <Show
      when={freshNote()}
      fallback={
        <Show when={restored()}>
          {(entry) => <RestoreTabNote entry={entry()} />}
        </Show>
      }
    >
      {(note) => (
        <p class="role-tab-notice" role="status">
          {note()}
        </p>
      )}
    </Show>
  );
  /** A letter that lies unread is no state that the header names, and another payer has its line. */
  const ownWait = () =>
    props.terminal.waits &&
    props.terminal.waits.reason !== "unread" &&
    props.terminal.waits.reason !== "payer_changed";
  /** A wait of the tab itself comes first (docs/contracts/tasks.md 9.2). */
  const deaf = () => props.terminal.deaf && !ownWait();
  const accountLabel = (id: string) =>
    accounts().find((account) => account.id === id)?.label ?? id;
  /** The role's task, unless the tab shows its own wait. */
  const ownTask = () => (ownWait() ? null : props.task);
  const stopClock = createStopClock(
    () => ownTask()?.ended?.why,
    () => ownTask()?.warning,
  );
  /** Why the role left its task, or what looks wrong while it works. */
  const taskMark = () =>
    holderMark(ownTask()?.ended, ownTask()?.warning, stopClock());
  const deafConcerns = useDeafFor(
    () => props.terminal,
    () => props.task,
  );
  /** Nothing to do, so it is said among the notes and not as a warning. */
  const deafQuiet = () =>
    deaf() &&
    (deafConcerns() !== "person" || props.terminal.waits?.reason !== "unread");
  const canReadMail = () =>
    deaf() && !deafQuiet() && props.terminal.read_waiting_mail;
  type MailPress = {
    generation: number;
    wait: string | undefined;
    result: MailProgress;
  };
  const [mailPress, setMailPress] = createSignal<MailPress>();
  // The reply and terminal.updated can arrive in either order. Only an accepted
  // press can follow the replacement, whose unread wait has a new id.
  const matchesMailPress = (
    press: MailPress,
    generation: number,
    wait: string | undefined,
  ) => {
    const result = press.result;
    // The last letter can be taken before the stop. The reply then
    // carries the same generation with no wait while the old wait is visible.
    const matches = (owner: Pick<MailPress, "generation" | "wait">) =>
      owner.generation === generation && (!wait || owner.wait === wait);
    return (
      matches(press) ||
      (typeof result === "object" && "sent" in result && matches(result.sent))
    );
  };
  let mailStatus: HTMLParagraphElement | undefined;
  createEffect(
    () => [props.terminal.generation, props.terminal.waits?.id] as const,
    ([generation, wait]) => {
      setMailPress((press) =>
        press && matchesMailPress(press, generation, wait) ? press : undefined,
      );
    },
  );
  const mailStatusText = () => {
    const stopped = props.terminal.mail_resume_refusal;
    if (stopped) return text.mailResumeRefusal[stopped];
    if (canReadMail()) return "";
    const press = mailPress();
    if (typeof press?.result === "object" && "refusal" in press.result)
      return press.result.refusal;
    if (press?.result === "pending") return strings.waiting.readMail.pending;
    if (deafQuiet()) return text.deafIdle;
    if (!press) return "";
    return props.terminal.unread_mail
      ? strings.waiting.readMail.waiting
      : strings.waiting.readMail.read;
  };
  // Follow roleNotes order within a tone. The launch already has its own chip.
  const warnings = createMemo(() => {
    const lines: { words: string; tone: "danger" | "warn" | "notice" }[] = [];
    if (!props.compact) return lines;
    const choice = local();
    if (choice && agent().last_error === "local_server_retry")
      lines.push({ words: server.retrying, tone: "warn" });
    const refused = refusal();
    if (refused) lines.push({ words: refused, tone: "danger" });
    if (choice?.context != null && choice.context < 32000)
      lines.push({
        words: server.small(choice.model, choice.context),
        tone: "warn",
      });
    const mark = taskMark();
    if (mark)
      lines.push({ ...mark, words: `${props.task?.key} ${mark.words}` });
    const recovery = backNote();
    if (recovery)
      lines.push({
        words: recovery,
        tone: back()?.kind === "failed" ? "danger" : "warn",
      });
    const gate = gateReason();
    if (gate) lines.push({ words: gate, tone: "warn" });
    const kind = hookProblem();
    const hooks = kind && problemText(kind, agent().client);
    if (hooks) lines.push({ words: hooks, tone: "warn" });
    const reread = rereadNote();
    if (reread) lines.push({ words: reread, tone: "notice" });
    const change = agent().model_change;
    if (change) lines.push({ words: modelChangeText(change), tone: "notice" });
    if (limitUnknown()) lines.push({ words: text.limitUnread, tone: "notice" });
    return lines;
  });
  const firstWarning = () =>
    warnings().find((line) => line.tone === "danger") ??
    warnings().find((line) => line.tone === "warn") ??
    warnings()[0];
  let detailsToggle: HTMLButtonElement | undefined;
  const openDetails = () => {
    detailsToggle?.focus();
    if (detailsToggle?.getAttribute("aria-expanded") === "false")
      detailsToggle.click();
  };
  /** Why the role waits, and a launch the client did not confirm. */
  const roleNotes = () => (
    <>
      <Show when={taskMark()}>
        {(mark) => (
          <p class="role-tab-notice" role="status">
            <span class="roster-task-key" translate="no">
              {props.task?.key}
            </span>{" "}
            <span class="stop-words" data-tone={mark().tone}>
              {mark().words}
            </span>
          </p>
        )}
      </Show>
      <Show when={backNote()}>
        {(note) => (
          <p class="role-tab-notice" data-comes-back-note role="status">
            <Show
              when={recovery()?.waiting === "claude_copy_approval"}
              fallback={note()}
            >
              <a
                href={planHref()}
                onClick={(event) => followInApp(event, planHref())}
              >
                {note()}
              </a>
            </Show>
          </p>
        )}
      </Show>
      {/* ADE-75: why a ceiling or a project share holds the role. */}
      <Show when={gateReason()}>
        {(reason) => (
          <p class="role-tab-gate" role="status">
            {reason()}
          </p>
        )}
      </Show>
      <Show when={launchWarning()}>
        {(current) => (
          <LaunchNotice
            launch={current()}
            program={clientNames[agent().client]}
            title={title()}
            onOpen={props.onOpenTab}
          />
        )}
      </Show>
      <Show when={hookProblem()}>
        {(kind) => <HookStatusLine kind={kind()} client={agent().client} />}
      </Show>
      <Show when={rereadNote()}>
        {(note) => (
          <p class="role-tab-notice" role="status" data-reread="">
            {note()}
          </p>
        )}
      </Show>
      <Show when={agent().model_change}>
        {(change) => (
          <p class="role-tab-notice" role="status">
            {modelChangeText(change())}
          </p>
        )}
      </Show>
      <Show when={limitUnknown()}>
        <p class="role-tab-notice" data-limit="unknown">
          {text.limitUnread}
        </p>
      </Show>
    </>
  );
  /** ADE-257: the managed Claude launch being prepared, or why it was refused. */
  const versionNote = () => (
    <ManagedLaunchNotice
      controls={props.controls}
      terminal={props.terminal}
      answer={packageAnswer}
    />
  );

  /** The refusal of a replacement, in the open form or on the page, offers a start by the plan. */
  const [planOffered, setPlanOffered] = createSignal(false);
  // A new session closes the form, so its refusal stands on the page, under the header.
  const handoverAnswer = createAnswerView(
    () => !pressedForm() && handoverError(),
    () => props.controls.handoverRunning(agent().role_id),
  );
  const handoverRefusal = (place?: AnswerView["place"]) => (
    <Show when={handoverError()}>
      {(error) => (
        <StartError
          controls={props.controls}
          error={error()}
          place={place}
          onPlanOffered={setPlanOffered}
          texts={handoverErrorText}
          note={handoverErrorNote()}
          attempted={props.controls.handoverAttempt(agent().role_id)}
          byPlan={(plan) => {
            const refused = props.controls.handoverAttempt(agent().role_id);
            if (!refused) return;
            setReplaced(refused.args.expect_generation);
            props.controls.runHandover(agent().role_id, refused.op, {
              ...refused.args,
              ...plan,
            });
            if (replacing()) closeOptions();
          }}
        />
      )}
    </Show>
  );
  /** The Dialogue's own refusal of that press; while it is prepared the header says so. */
  const managedInForm = () => {
    const launch = props.controls.managedLaunchFor(props.terminal);
    return (
      pressedForm() && launch !== undefined && launch.state !== "preparing"
    );
  };
  /**
   * The page keeps the refusal of an earlier move or setting, which a pack's own refusal does not
   * replace.
   */
  const replaceError = () =>
    props.controls.refusedWindow() ? null : props.controls.operationError();
  /** ADE-643: why the open form's last press started nothing. */
  const formRefusal = () => (
    <Show
      when={
        managedInForm() ||
        restarted() === "window" ||
        (pressedForm() && (replaceError() || handoverError()))
      }
    >
      <div class="handover-refusal">
        <Show when={managedInForm()}>{versionNote()}</Show>
        <Show when={pressedForm() && replaceError()}>
          {(error) => (
            <StartError
              controls={props.controls}
              error={error()}
              onPlanOffered={setPlanOffered}
              texts={moveErrorText}
              attempted={props.controls.attemptedLaunch()}
              byPlan={(plan) => {
                const refused = props.controls.attemptedLaunch();
                if (refused?.op === "agent.relaunch")
                  goOnInForm({ ...refused.args, ...plan });
              }}
            />
          )}
        </Show>
        <Show when={pressedForm()}>{handoverRefusal()}</Show>
        {restartedHere()}
      </div>
    </Show>
  );

  const confirmation = () => (
    <Show when={pending()}>
      {(action) => (
        <div
          class="core-confirm"
          role="group"
          aria-label={text.confirmRunning}
          onPointerDown={press.begin}
          ref={requireFreshEnter}
          onKeyDown={(event) => {
            if (event.key !== "Escape") return;
            if (panel()) closeOptions();
            else setPending(undefined);
          }}
        >
          <p id={confirmNoteId}>
            {action().warning ??
              (action().label === text.stopNow
                ? text.returnStopWarning
                : text.confirmDetail(action().label))}
          </p>
          <Show when={confirmAccountLine()}>{(line) => <p>{line()}</p>}</Show>
          <Show when={confirmCost()}>
            {(line) => (
              <p id={confirmCloudId} class="role-launch-cost">
                {line()}
              </p>
            )}
          </Show>
          <button
            type="button"
            class="danger"
            ref={(element) => {
              confirmButton = element;
              setConfirmFocused(false);
            }}
            aria-describedby={
              confirmCost()
                ? `${confirmNoteId} ${confirmCloudId}`
                : confirmNoteId
            }
            disabled={Boolean(confirmationBlock()) && !keepConfirmFocus()}
            aria-disabled={keepConfirmFocus() ? "true" : undefined}
            onFocus={() => setConfirmFocused(true)}
            onBlur={() => setConfirmFocused(false)}
            onKeyDown={(event) => {
              if (keepConfirmFocus()) {
                if (event.key === "Enter" || event.key === " ")
                  event.preventDefault();
              } else {
                press.key(event);
              }
            }}
            onClick={() => confirm(action())}
          >
            {confirmationBlock() === "checking" ||
            (confirmedCharge() && chargeProgress.active())
              ? strings.core.launchAccount.checkingCharges
              : text.confirmYes(action().label)}
          </button>
          <button
            type="button"
            class="quiet"
            ref={(element) => (confirmCancel = element)}
            onClick={() => setPending(undefined)}
          >
            {text.cancel}
          </button>
        </div>
      )}
    </Show>
  );

  // ADE-281: the palette reads the reasons these buttons show and runs an
  // action through them, so a stop still asks first and a form still opens.
  let section: HTMLElement | undefined;
  // Opening a tab from the roster's unconfirmed-launch warning shows its reason.
  createEffect(
    () =>
      Boolean(
        props.visible && props.controls.detailsAsked() === props.terminal.id,
      ),
    (asked) => {
      if (!asked) return;
      props.controls.askDetails(undefined);
      if (!props.compact) return;
      onSettled(() => {
        openDetails();
        onSettled(() =>
          section
            ?.querySelector<HTMLElement>(
              '.role-details .role-launch[data-launch="unverified"]',
            )
            ?.scrollIntoView({ block: "nearest" }),
        );
      });
    },
  );
  const answer = (reason: string | undefined): ActionState =>
    reason === undefined
      ? { kind: "ready" }
      : props.controls.client() &&
          (reason === busyReason() ||
            reason === text.busy ||
            reason === strings.accounts.plan.checking)
        ? { kind: "busy", reason }
        : { kind: "unavailable", reason };
  /**
   * Focuses the first control inside the open form's part `selector`. From
   * the palette's other tab the forms here take the focus without a scroll
   * (arrival.ts, review B32).
   */
  const focusIn = (selector: string) =>
    onSettled(() =>
      focusQuietly(
        optionsForm?.querySelector<HTMLElement>(
          `${selector} :is(button, [role="combobox"], select, input)`,
        ),
      ),
    );
  const notice = useNotice();
  const paletteStartReason = (session: LaunchSession) =>
    (session === "resume" ? resumeReason() : busyReason()) ??
    naming(session, true) ??
    (awaitingAccount(session) ? strings.accounts.plan.checking : undefined);
  const showStoppedStart = (session: LaunchSession) => {
    setPaletteStart({
      terminal: props.terminal.id,
      generation: props.terminal.generation,
      session,
    });
    if (!props.single && !props.stoppedStartMount) props.onScreen?.();
  };
  const focusStoppedStart = (session: LaunchSession) => {
    showStoppedStart(session);
    const active = expectArrival({ target: startButton });
    onSettled(() => {
      if (active()) focusQuietly(startButton(), { preventScroll: true });
    });
  };
  const [menuFocus, setMenuFocus] = createSignal<{
    session: LaunchSession;
    request: AbortController;
    opener: Element | null;
  }>();
  const menuFocusStayed = (
    target: EventTarget | null,
    opener: Element | null,
  ) =>
    !target ||
    target === opener ||
    target === document.body ||
    target === document.documentElement;
  onCleanup(() => menuFocus()?.request.abort());
  createEffect(
    () => {
      const wish = menuFocus();
      if (!wish || wish.request.signal.aborted) return;
      const active = document.activeElement;
      if (
        menuOpen() ||
        paletteSession() !== wish.session ||
        !menuFocusStayed(active, wish.opener)
      )
        return { wish, button: undefined };
      // Release the menu gesture's held terms before focusing the fresh Start.
      if (
        startSession() !== wish.session ||
        startActionReason() ||
        startActionUnavailable()
      )
        return;
      const button = startButton();
      if (button) return { wish, button };
    },
    (ready) => {
      if (!ready || ready.wish.request.signal.aborted) return;
      ready.wish.request.abort();
      setMenuFocus(undefined);
      const active = document.activeElement;
      if (
        ready.button?.isConnected &&
        !ready.button.disabled &&
        menuFocusStayed(active, ready.wish.opener)
      )
        focusQuietly(ready.button, { preventScroll: true });
    },
  );
  const focusStartAfterMenu = (session: LaunchSession) => {
    menuFocus()?.request.abort();
    const request = new AbortController();
    const active = document.activeElement;
    const opener =
      active === menuButton || menuPanel?.contains(active) ? active : null;
    const cancel = () => {
      request.abort();
      setMenuFocus(undefined);
    };
    const capture = { capture: true, signal: request.signal };
    window.addEventListener("pointerdown", cancel, capture);
    window.addEventListener("keydown", cancel, capture);
    window.addEventListener("blur", cancel, { signal: request.signal });
    document.addEventListener(
      "focusin",
      (event) => {
        if (!menuFocusStayed(event.target, opener)) cancel();
      },
      capture,
    );
    closeMenu();
    showStoppedStart(session);
    setMenuFocus({ session, request, opener });
  };
  const runMenuStart = (
    label: string,
    session: LaunchSession,
    button: HTMLButtonElement,
  ) => {
    const gesture = menuPress();
    const pressed =
      pressedMenuStart?.press === gesture ? pressedMenuStart : undefined;
    pressedMenuStart = undefined;
    if (blurredPress()) return;
    if (stoppedInMenu()) {
      if (
        pressed &&
        (pressed.button !== button ||
          pressed.session !== session ||
          !sameStamp(pressed.target, menuStartTarget(session)))
      )
        return;
      // An unread running row cannot authorize a stopped start.
      const wasRunning =
        pressed?.running ?? (gesture.opening === menu() && gesture.running);
      if (wasRunning && (!pressed?.account || !pressed.payer)) {
        focusStartAfterMenu(session);
        return;
      }
      const sameTerms = pressed
        ? sameStamp(pressed.terms, startTerms(session))
        : sameStartPress(session);
      if (!sameTerms) return;
      const account = launchAccount(session);
      const cost = stoppedCost(session);
      const shownAtPress = pressed
        ? pressed.account === account && pressed.cost === cost
        : true;
      let disclosed =
        shownAtPress &&
        menuStartHint(session) === account &&
        menuCost(session) === cost;
      if (pressed?.running) {
        const request = shownNow(session, sessionResolution(session));
        const requestedAccount =
          ("account_id" in request ? request.account_id : undefined) ??
          request.expect_account_id;
        disclosed =
          shownAtPress &&
          pressed.payer === menuPayerId(session) &&
          pressed.payer === requestedAccount;
      }
      if (!disclosed) {
        focusStartAfterMenu(session);
        return;
      }
    }
    relaunches(
      label,
      session,
      (run) => closeThen(run)(),
      () => session === "new" || (!resumeOwn() && !resumeReason()),
    )();
  };
  const runPaletteStart = (label: string, session: LaunchSession) => {
    if (paletteStartReason(session)) return;
    if (stopped() && stoppedCost(session)) {
      focusStoppedStart(session);
      return;
    }
    setPaletteStart(undefined);
    relaunches(label, session, undefined, () => true, true)();
  };
  const modeOptions = () => {
    const launch = stopped()
      ? props.controls.managedLaunchFor(props.terminal)
      : undefined;
    return props.sandbox ||
      !props.onModeSwitch ||
      (launch && launch.state !== "preparing")
      ? []
      : dialogueModes(props.terminal);
  };
  const stoppedModes = () =>
    props.terminal.state !== "running" && modeOptions().length > 0;
  const modeReason = () =>
    busyReason() ?? (props.modeSwitchBusy ? text.busy : undefined);
  const modeKeepsStartAccount = () =>
    (managedStart()?.session ?? startSession()) === "resume" &&
    (namedAccount("resume") ??
      shownNow("resume", resolutions.resume.shown()).expect_account_id) ===
      resumeAccount();
  const modeCostId = createUniqueId();
  const modeCost = () =>
    modeKeepsStartAccount()
      ? undefined
      : accountCostHint(
          props.controls
            .accounts()
            ?.list()
            .find(({ id }) => id === resumeAccount()),
        );
  const stoppedModeDescription = () =>
    [
      limitHolds() && !supportsFullLimit(props.controls.client())
        ? limitNoteId
        : undefined,
      startDescription(modeKeepsStartAccount()),
      modeCost() ? modeCostId : undefined,
    ]
      .filter(Boolean)
      .join(" ") || undefined;
  const modeButtons = () => (
    <div class="dialogue-mode-buttons">
      <For each={modeOptions()}>
        {(managed) => (
          <button
            type="button"
            class="quiet"
            ref={requireFreshEnter}
            disabled={Boolean(modeReason())}
            aria-describedby={stoppedModeDescription()}
            onClick={() => props.onModeSwitch?.(managed)}
          >
            {dialogueModeLabel(props.terminal, managed)}
          </button>
        )}
      </For>
    </div>
  );
  const stoppedStart = (inHeader = false) => (
    <div
      class="role-tab-start-actions"
      data-start-fresh={primaryStartsFresh() ? "" : undefined}
    >
      {startAction()}
      <Show when={stoppedModes() && !(inHeader && primaryStartsFresh())}>
        {modeButtons()}
      </Show>
    </div>
  );
  const host: RoleHost = {
    visible: () => Boolean(section && isRendered(section)),
    say: (reason) => notice.say(reason, lateFor),
    state(id) {
      switch (id) {
        case "role.terminal":
          return props.onScreen ? answer(undefined) : undefined;
        case "role.dialogue":
          return props.onDialog ? answer(undefined) : undefined;
        case "role.modeTerminal":
        case "role.modeDialogue":
          return modeOptions().includes(id === "role.modeDialogue")
            ? answer(modeReason())
            : undefined;
        case "role.start":
          if (props.terminal.state === "running")
            return {
              kind: "unavailable",
              reason: strings.actions.reasons.running,
            };
          // After the Dialogue has refused, it starts the role in its
          // terminal (ADE-266), as the button does.
          if (managedFallback()) return answer(undefined);
          return answer(paletteStartReason(defaultStartSession()));
        case "role.stop":
          return answer(stopReason());
        case "role.resume":
          return props.sandbox
            ? undefined
            : answer(paletteStartReason("resume"));
        case "role.restart":
          return answer(paletteStartReason("new"));
        case "role.replace":
          return answer(busyReason());
        case "role.changeModel":
        case "role.changeAccount":
        case "role.remove":
          return props.sandbox ? undefined : answer(busyReason());
        case "role.changeSet":
          return !props.sandbox && control() && canChangeSet()
            ? answer(undefined)
            : undefined;
        case "role.compaction":
          return !props.sandbox && control() && canEditCompaction()
            ? answer(undefined)
            : undefined;
        case "role.recovery":
          return !props.sandbox && control() ? answer(undefined) : undefined;
      }
    },
    run(id) {
      closeMenu();
      // A question asks only while the agent works (see `guarded`).
      const asks = props.terminal.state === "running";
      switch (id) {
        case "role.terminal":
          props.onScreen?.();
          return Boolean(props.onScreen);
        case "role.dialogue":
          props.onDialog?.();
          return Boolean(props.onDialog);
        case "role.modeTerminal":
        case "role.modeDialogue": {
          const managed = id === "role.modeDialogue";
          return (
            modeOptions().includes(managed) &&
            (props.onModeSwitch?.(managed) ?? false)
          );
        }
        case "role.start": {
          const fallback = managedFallback();
          if (fallback) {
            fallback();
            return false;
          }
          const session = defaultStartSession();
          runPaletteStart(startSessionLabel(session), session);
          return asks;
        }
        case "role.stop":
          stopAgent();
          return asks;
        case "role.resume": {
          // A working agent's «⋯» names this «Перезапустить ту же сессию».
          const label = lead() === "stop" ? text.restartSession : text.resume;
          runPaletteStart(label, "resume");
          return asks;
        }
        case "role.restart":
          runPaletteStart(text.newSession, "new");
          return asks;
        case "role.changeModel":
          if (!replacing()) toggleOptions("replace");
          focusIn(".handover-model");
          return true;
        case "role.changeAccount":
          if (panel() !== accountPanel())
            toggleOptions(
              accountPanel(),
              accountPanel() === "replace" ? replaceAccountId : undefined,
            );
          else
            focusOptions(
              accountPanel() === "replace" ? replaceAccountId : undefined,
            );
          return true;
        case "role.replace":
          if (!replacing()) toggleOptions("replace");
          else focusOptions();
          return true;
        case "role.changeSet":
          // The set's choices open inside «⋯» and take the focus there.
          closeOptions(false);
          openMenu();
          setSetForm(true);
          onSettled(() => {
            const form = menuPanel?.querySelector(".role-set-form");
            focusQuietly(
              form?.querySelector<HTMLElement>("input:checked") ??
                form?.querySelector<HTMLElement>("input"),
            );
          });
          return true;
        // ADE-289's settings in «⋯»; each form takes the focus when it opens.
        case "role.compaction":
        case "role.recovery": {
          const kind = id === "role.compaction" ? "compaction" : "recovery";
          if (panel() === kind)
            onSettled(() =>
              focusQuietly(
                optionsPanel?.querySelector<HTMLElement>(
                  "input, button, select",
                ),
              ),
            );
          else toggleOptions(kind);
          return true;
        }
        case "role.remove":
          askRemoval();
          return true;
      }
    },
  };
  createEffect(
    () => agent().role_id,
    (roleId) => roleHosts.register(roleId, host),
  );

  const limitStatus = () => (
    <Show when={limitNote()}>
      {(note) => (
        <div class="role-tab-limit">
          <p id={limitNoteId} role={note().restore ? "status" : undefined}>
            {note().line}
          </p>
          <Show
            when={resetWait()}
            fallback={
              <RoleAction
                label={moveBlock() ? replaceLabel() : text.moveMenu}
                reason={busyReason()}
                run={changeAccount}
                expanded={panel() === accountPanel()}
                compact
              />
            }
          >
            <Show when={canGoOn()}>
              <RoleAction
                label={text.goOn}
                reason={busyReason()}
                run={goOn}
                freshEnter
                compact
              />
            </Show>
          </Show>
          <Show when={chosenClient()}>
            <RoleAction
              label={text.changeClient}
              run={(event) => {
                closeMenu();
                toggleOptions("client", undefined, event.currentTarget);
              }}
              expanded={panel() === "client"}
              compact
            />
          </Show>
        </div>
      )}
    </Show>
  );
  const accountStatus = () => (
    <>
      <Show when={moveNotice()}>
        {(notice) => (
          <div class="role-tab-limit">
            <p role="status">{notice().line}</p>
            <Show when={notice().checkAccountId}>
              {(id) => (
                <button
                  type="button"
                  class="ov-button"
                  aria-haspopup="dialog"
                  onClick={({ currentTarget }) => {
                    setCheckedMove({
                      accountId: id(),
                      generation: props.terminal.generation,
                    });
                    openCharges(currentTarget, id());
                  }}
                >
                  {strings.accounts.extraCharges.check}
                </button>
              )}
            </Show>
          </div>
        )}
      </Show>
      <Show when={accountPlan.enabled()}>
        <AccountPlanStatus
          preview={accountPlan.preview}
          role={roleTitle(title())}
          name={accountPlan.name}
          editHref={planHref()}
          nextSaid={nextSaid() || moveNotice()?.continues}
          checkingSaid={Boolean(naming(startSession()) && startHint())}
          chargeBlockSaid={Boolean(moveNotice())}
          showBlocked={
            !noRoomSaid() &&
            ((props.terminal.state !== "running" &&
              props.terminal.state !== "starting") ||
              !!(
                gateReason() ||
                reachedLimit() ||
                props.terminal.account_move_blocked
              ))
          }
          showUsage
        />
      </Show>
      <Show when={switchLine()}>
        {(line) => (
          <p class="role-tab-notice" role="status">
            {line()}
          </p>
        )}
      </Show>
      <Show
        when={returnDelayText(
          props.terminal.account_return_delay,
          accountLabel,
          clock(),
        )}
      >
        {(line) => (
          <p class="role-tab-notice" role="status">
            {line()}
          </p>
        )}
      </Show>
      <Show when={modelLine()}>
        {(line) => (
          <p class="role-tab-notice" role="status">
            {line()}
          </p>
        )}
      </Show>
      <Show when={props.terminal.account_move_blocked && !moveNotice()}>
        <div class="role-tab-notice">
          <p>
            {moveNoticeText(
              props.terminal,
              accountLabel,
              clock(),
              limitNote()?.limit || limitOver() !== null,
            )}
            <Show when={blockedByHold(props.terminal)}>
              {" "}
              <LiftHoldLink />
            </Show>
          </p>
          <Show when={noticeSkips(props.terminal).length}>
            <ul>
              {noticeSkips(props.terminal).map(
                ({ account_id, reason, until }) => (
                  <li>
                    {accountLabel(account_id)} · {moveSkipText(reason, until)}
                  </li>
                ),
              )}
            </ul>
          </Show>
        </div>
      </Show>
    </>
  );
  const account = () => (
    <Show when={!props.sandbox && currentAccountLabel()}>
      {(account) => (
        <div class="role-tab-account">
          <dt>{text.account}</dt>
          <dd title={account()}>{account()}</dd>
        </div>
      )}
    </Show>
  );
  const phone = createMedia(PHONE_QUERY);
  /** A phone's one line has room for the verdict alone; the card has it whole. */
  const chipVerdict = () => {
    const hand = phone() ? handedIn(props.terminal, recovery()) : undefined;
    return hand && "verdict" in hand && badge() === handedInTitle(hand)
      ? strings.terminal.handedIn.short[hand.verdict]
      : undefined;
  };
  const compactSummary = () =>
    launchWarning() ? summary() : (chipVerdict() ?? summary());
  const effectiveState = () => {
    if (waitsForKey(props.terminal)) return "waiting_key";
    if (
      props.terminal.state === "running" &&
      hasOpenDecision(props.terminal) &&
      props.terminal.key_sign_in_refusal
    )
      return "waiting_approval";
    if (waitsForDecision(props.terminal)) return "waiting_decision";
    return agent().state;
  };
  const stateChip = (compact: boolean) => {
    const foldedCopy = () =>
      !compact && props.compact === true && phone() && !showStateDot();
    return (
      <span
        class={foldedCopy() ? "role-details-state" : "role-tab-state"}
        aria-hidden={foldedCopy() ? "true" : undefined}
        data-state={effectiveState()}
        data-comes-back={back()?.kind}
        data-recovery-reset={namesReset() ? "" : undefined}
        data-blocked={blocked() ? "" : undefined}
        data-resumed={
          props.terminal.waits?.reason === "resumed_idle" ? "" : undefined
        }
        data-launch={compact ? launchWarning()?.state : undefined}
        title={
          compact
            ? summary()
            : chipVerdict()
              ? badge()
              : hooks().place === "tooltip"
                ? text.hookStatus.reported(hooks().reportedAt ?? null)
                : undefined
        }
      >
        {compact ? compactSummary() : (chipVerdict() ?? badge())}
      </span>
    );
  };
  const details = () => (
    <div class="role-tab-who">
      <div class="role-tab-title">
        {/* ADE-266: on the folded line the selected tab names the agent. */}
        <h5
          id={heading}
          class={folded() ? "visually-hidden" : undefined}
          title={title()}
        >
          {title()}
        </h5>
        <DeafMark shown={deaf()} terminal={props.terminal} task={props.task} />
        {/* The sandbox's stand-in shows the mark of the client it plays. */}
        <ClientName client={agent().client}>
          {props.sandbox
            ? strings.core.sandbox.client
            : clientNames[agent().client]}
        </ClientName>
        <Show
          when={
            !props.sandbox &&
            props.terminal.state === "running" &&
            agent().sandbox === "worktree"
          }
        >
          <span class="worktree-sandbox-mark">
            {strings.worktreeSandbox.mark}
          </span>
        </Show>
        <Show
          when={
            !props.sandbox &&
            permissionMark(
              props.terminal,
              agent(),
              saved().permission,
              props.controls.newRolesPermission(),
            )
          }
        >
          {(mark) => <span class="worktree-sandbox-mark">{mark()}</span>}
        </Show>
        {stateChip(false)}
      </div>
      <Show when={local()}>
        {(choice) => (
          <div class="role-tab-local">
            <div translate="no" class="role-tab-notice">
              {server.source} · {choice().model}
            </div>
            <div
              class={
                (choice().context ?? Infinity) < 32000
                  ? "role-tab-notice local-warning"
                  : "role-tab-notice"
              }
            >
              {choice().context == null
                ? server.unknownContext
                : choice().context! < 32000
                  ? server.small(choice().model, choice().context!)
                  : server.context(choice().context!)}
            </div>
            <Show when={agent().last_error === "local_server_retry"}>
              <p class="role-tab-notice local-warning" role="status">
                {server.retrying}
              </p>
            </Show>
            <Show when={refusal()}>
              <p class="core-error" role="alert">
                {refusal()}
              </p>
            </Show>
          </div>
        )}
      </Show>
      <div
        class="role-tab-metadata"
        data-control-pending={controlPending() ? "" : undefined}
      >
        <dl class="role-tab-facts" data-stopped={stopped() ? "" : undefined}>
          <Show
            when={!props.compact || !limitNote() || props.stoppedNotesMount}
          >
            {account()}
          </Show>
          <Show when={!local() && tabDefaults()}>
            <div>
              <dt class="visually-hidden">
                {text.model} / {text.effort}
              </dt>
              <dd>{strings.modelPicker.defaultModelAndEffort}</dd>
            </div>
          </Show>
          <Show when={!local() && !tabDefaults()}>
            <div>
              <dt>{text.model}</dt>
              <dd {...modelIdAttributes(tabModel())}>
                {modelName(tabModel() ?? "") || text.default}
              </dd>
            </div>
          </Show>
          {/* ADE-23b N8: the stand-in has no effort to show. */}
          <Show when={!props.sandbox && !local() && !tabDefaults()}>
            <div>
              <dt>{text.effort}</dt>
              <dd>{effortLabel(agent().effort ?? "")}</dd>
            </div>
          </Show>
          <Show when={limit()}>
            {(value) => (
              <div
                data-limit
                class={limitUnknown() ? "role-tab-limit-unknown" : undefined}
              >
                <dt>{text.limit}</dt>
                <dd>{value()}</dd>
              </div>
            )}
          </Show>
          <Show when={total()}>
            {(value) => (
              <div class="role-tab-usage">
                <dt>{text.usage}</dt>
                <dd>{value()}</dd>
              </div>
            )}
          </Show>
          <Show when={agent().document_language_delivery === "not_sent"}>
            <div class="role-tab-document-language">
              <dt>{settingText("document_language", "label")}</dt>
              <dd>{strings.documentLanguage.delivery.not_sent}</dd>
            </div>
          </Show>
        </dl>
        <Show when={control()}>
          {(current) => <RoleControlLine control={current()} />}
        </Show>
      </div>
      <Show when={!folded()}>{roleNotes()}</Show>
    </div>
  );
  const showStateDot = createMemo(() => {
    if (props.compact !== true || props.terminal.state !== "running")
      return false;
    const state = effectiveState();
    const dotStates = phone()
      ? ["starting", "running", "waiting_input"]
      : [
          "starting",
          "running",
          "waiting_input",
          "waiting_approval",
          "unknown",
        ];
    return (
      dotStates.includes(state) &&
      (!phone() || !hasOpenDecision(props.terminal)) &&
      !launchWarning() &&
      !deaf() &&
      !back() &&
      props.terminal.waits?.reason !== "resumed_idle" &&
      props.terminal.waits?.reason !== "limit_reset" &&
      !limitNote()
    );
  });
  const detailsLabel = () =>
    showStateDot() ? text.details + ", " + summary() : text.details;

  const header = (
    <section
      class="role-tab-header"
      tabindex={-1}
      ref={(element) => (section = element)}
      aria-labelledby={heading}
      data-single={props.single ? "" : undefined}
      data-folded={folded() ? "" : undefined}
      data-view-switch={props.viewSwitch ? "" : undefined}
    >
      <Show when={managedFallback()}>
        <span id={managedNoteId} class="visually-hidden">
          {strings.terminal.dialogue.composer.startsInTerminal}
        </span>
      </Show>
      <Show when={!folded()}>
        {restoreNote()}
        <Show when={!managedInForm()}>{versionNote()}</Show>
      </Show>
      <div class="role-tab-row">
        <Show when={props.single}>
          <span class="role-tab-tile" aria-hidden="true">
            <ClientMark client={agent().client} />
          </span>
        </Show>
        <Show when={props.compact} fallback={details()}>
          <div
            class="role-summary"
            data-state-dot={showStateDot() ? "" : undefined}
          >
            <MoreMenu
              class="role-details"
              label={text.details}
              toggleLabel={detailsLabel()}
              icon={
                <>
                  <InfoIcon />
                  <span
                    class="role-details-state-dot"
                    data-state={effectiveState()}
                    data-blocked={blocked() ? "" : undefined}
                    aria-hidden="true"
                  />
                </>
              }
              toggleRef={(button) => (detailsToggle = button)}
            >
              {details()}
              {roleNotes()}
            </MoreMenu>
            <DeafMark
              shown={deaf()}
              terminal={props.terminal}
              task={props.task}
            />
            <Show when={!(phone() && showStateDot())}>{stateChip(true)}</Show>
            <Show when={!props.stoppedNotesMount && limitNote()}>
              <dl class="role-tab-facts">{account()}</dl>
            </Show>
          </div>
        </Show>
        <div
          class="role-tab-actions"
          ref={(element) => {
            actionsBox = element;
            // The portaled toolbar needs a listener on its DOM ancestor.
            element.addEventListener("focusin", (event) => {
              if (
                menuOpen() &&
                event.target instanceof Element &&
                event.target.closest(".terminal-tools-slot")
              )
                closeMenu();
            });
          }}
          onKeyDown={(event) => {
            if (event.key !== "Escape" || !menuOpen()) return;
            if (event.defaultPrevented) return;
            event.preventDefault();
            closeMenu();
            menuButton?.focus();
          }}
          onFocusOut={(event) => {
            const next = event.relatedTarget;
            if (next instanceof Node && !actionsBox?.contains(next))
              closeMenu();
          }}
        >
          {props.terminalTools}
          <div class="role-tab-lead">
            <Switch>
              <Match when={lead() === "stop"}>{stopAction()}</Match>
              <Match when={!startMount()}>{stoppedStart(true)}</Match>
            </Switch>
          </div>
          <Show when={startMount()} keyed>
            {(mount) => <Portal mount={mount}>{stoppedStart()}</Portal>}
          </Show>
          <Show when={stoppedModes() && modeCost()}>
            {(line) => (
              <span id={modeCostId} class="visually-hidden">
                {line()}
              </span>
            )}
          </Show>
          <Show when={!props.folded && props.onDialog}>
            {(open) => <TerminalDialogueButton open={open()} />}
          </Show>
          <button
            type="button"
            class="icon-button role-tab-more"
            ref={(element) => (menuButton = element)}
            title={text.more}
            aria-label={text.more}
            aria-expanded={menuOpen() ? "true" : "false"}
            aria-controls={menuId}
            onClick={toggleMenu}
          >
            <MoreIcon />
          </button>
          <div
            id={menuId}
            ref={(element) => (menuPanel = element)}
            class="role-tab-menu"
            role="group"
            aria-label={text.more}
            hidden={!menuOpen()}
            onPointerDown={press.begin}
            onScroll={(event) => {
              menuScroll.at = event.currentTarget.scrollTop;
            }}
          >
            <Show when={menuOpen() && menuLine()}>
              <p id={menuLineId} class="role-menu-line">
                {menuLine()}
              </p>
            </Show>
            <Show when={menuOpen() && props.places}>
              {(places) => (
                <Show when={places().of(props.terminal)}>
                  {(place) => (
                    <RolePlaceGroup
                      place={place()}
                      places={places()}
                      close={closeMenu}
                    />
                  )}
                </Show>
              )}
            </Show>
            <Show when={menuOpen() && modeOptions().length > 0}>
              <div class="role-menu-group">
                <For each={modeOptions()}>
                  {(managed) => (
                    <RoleAction
                      label={dialogueModeLabel(props.terminal, managed)}
                      freshEnter
                      reason={modeReason()}
                      describedBy={
                        stoppedModes() ? stoppedModeDescription() : undefined
                      }
                      run={closeThen(() => props.onModeSwitch?.(managed))}
                    />
                  )}
                </For>
              </div>
            </Show>
            <Show when={menu()?.resume || menu()?.newSession}>
              <div class="role-menu-group">
                <Show when={menu()?.resume}>
                  <RoleAction
                    label={menuResumeLabel()}
                    freshEnter
                    onPointerDown={(event) => beginMenuStart("resume", event)}
                    onKeyDown={(event) => beginMenuStart("resume", event)}
                    icon={<RestartIcon />}
                    unavailable={menuStartUnavailable("resume")}
                    hint={menuStartHint("resume")}
                    hintNote={menuCost("resume")}
                    hintNoteRoom={resumeMenuCostRoom()}
                    describedBy={menuLine() ? menuLineId : undefined}
                    run={({ currentTarget }) =>
                      runMenuStart(menuResumeLabel(), "resume", currentTarget)
                    }
                  />
                </Show>
                <Show when={menu()?.newSession}>
                  <RoleAction
                    label={text.newSession}
                    freshEnter
                    onPointerDown={(event) => beginMenuStart("new", event)}
                    onKeyDown={(event) => beginMenuStart("new", event)}
                    icon={<PlusIcon />}
                    unavailable={menuStartUnavailable("new")}
                    describedBy={busyLineId()}
                    hint={menuStartHint("new")}
                    hintNote={menuCost("new")}
                    hintNoteRoom={newMenuCostRoom()}
                    run={({ currentTarget }) =>
                      runMenuStart(text.newSession, "new", currentTarget)
                    }
                  />
                </Show>
              </div>
            </Show>
            <Show when={menuOpen()}>
              <div class="role-menu-group">
                <RoleAction
                  label={replaceLabel()}
                  icon={<SwapIcon />}
                  unavailable={Boolean(busyReason())}
                  describedBy={busyLineId()}
                  hintLead={moveChoiceInMenu()?.blocked}
                  hint={strings.handover.newSessionNote}
                  run={closeThen(() => toggleOptions("replace"))}
                />
                <Show when={moveChoiceInMenu() && !moveChoiceInMenu()?.blocked}>
                  <RoleAction
                    label={text.moveMenu}
                    icon={<SwapIcon />}
                    unavailable={Boolean(busyReason())}
                    describedBy={busyLineId()}
                    hint={text.accountNote}
                    run={closeThen(() => toggleOptions("move"))}
                  />
                </Show>
                <Show when={chosenClient()}>
                  {(client) => (
                    <RoleAction
                      label={strings.terminal.single.client}
                      icon={<GearIcon />}
                      hint={strings.accounts.clients[client()]}
                      run={closeThen(() => toggleOptions("client"))}
                    />
                  )}
                </Show>
                <Show when={canSetSandbox()}>
                  <RoleAction
                    label={strings.worktreeSandbox.label}
                    icon={<GearIcon />}
                    run={closeThen(() => toggleOptions("sandbox"))}
                  />
                </Show>
                <Show when={!props.sandbox}>
                  <Show when={showLanguage()}>
                    <RoleAction
                      label={strings.answerLanguage.label}
                      icon={<ChatIcon />}
                      hint={[languageName(saved().language), languageNote()]
                        .filter(Boolean)
                        .join(". ")}
                      run={closeThen(() => toggleOptions("language"))}
                    />
                  </Show>
                  <RoleAction
                    label={strings.rolePermission.label}
                    icon={<ShieldIcon />}
                    hint={permissionHint(
                      menu()?.compactPermission
                        ? undefined
                        : clientPromptsLine(clientPrompts(), agent().client),
                    )}
                    room={
                      clientDecides() && !menu()?.compactPermission
                        ? permissionHint(
                            longestClientPromptsLine(agent().client),
                          )
                        : undefined
                    }
                    run={closeThen(() => toggleOptions("permission"))}
                  />
                </Show>
                <Show when={!props.sandbox && control()}>
                  {(current) => (
                    <>
                      <Show when={canChangeSet()}>
                        <RoleAction
                          label={strings.control.role.changeSet}
                          icon={<ShieldIcon />}
                          buttonRef={(button) => (setButton = button)}
                          run={() => setSetForm(!setForm())}
                          expanded={setForm()}
                        />
                        <Show when={setForm()}>
                          <RoleSetOptions
                            roleId={agent().role_id}
                            title={title()}
                            current={current().set}
                            choices={roleSets()}
                            onClose={() => {
                              setSetForm(false);
                              onSettled(() => setButton?.focus());
                            }}
                          />
                        </Show>
                      </Show>
                      <Show when={canEditCompaction()}>
                        <RoleAction
                          label={strings.control.role.compactionSettings}
                          icon={<MemoryIcon />}
                          run={closeThen(() => toggleOptions("compaction"))}
                        />
                      </Show>
                      <RoleAction
                        label={strings.control.recovery.menu}
                        icon={<GearIcon />}
                        hintNote={
                          nobodyReturns(recovery())
                            ? strings.control.recovery.nobodyReturns
                            : undefined
                        }
                        run={closeThen(() => toggleOptions("recovery"))}
                      />
                    </>
                  )}
                </Show>
              </div>
            </Show>
            <Show when={!props.sandbox && menuOpen()}>
              <div class="role-menu-group">
                <RoleAction
                  label={text.remove}
                  danger
                  icon={<TrashIcon />}
                  unavailable={Boolean(busyReason())}
                  describedBy={busyLineId()}
                  run={closeThen(askRemoval)}
                  expanded={removing()}
                />
              </div>
            </Show>
          </div>
        </div>
      </div>
      <ReadWaitingMailButton
        terminal={canReadMail() ? props.terminal : undefined}
        onGone={() => {
          const target = mailStatus?.isConnected ? mailStatus : section;
          target?.focus({ preventScroll: true });
        }}
        onProgress={(tab, result) => {
          const press = result && {
            generation: tab.generation,
            wait: tab.waits?.id,
            result,
          };
          if (!press) {
            setMailPress((current) =>
              current?.generation === tab.generation &&
              current.wait === tab.waits?.id
                ? undefined
                : current,
            );
          } else if (
            matchesMailPress(
              press,
              props.terminal.generation,
              props.terminal.waits?.id,
            )
          ) {
            setMailPress(press);
          }
        }}
      />
      <Show
        when={
          props.terminal.mail_resume_refusal ||
          (!props.compact && deafQuiet()) ||
          canReadMail() ||
          mailPress()
        }
      >
        <p
          class={
            props.terminal.mail_resume_refusal
              ? "read-waiting-mail-status role-tab-notice"
              : mailStatusText()
                ? "muted read-waiting-mail-status role-tab-notice"
                : "muted read-waiting-mail-status"
          }
          role="status"
          tabindex={-1}
          ref={(element) => (mailStatus = element)}
        >
          {mailStatusText()}
        </p>
      </Show>
      <Show
        when={
          !props.terminal.key_sign_in_refusal &&
          props.terminal.key_route_refusal
        }
      >
        {(reason) => (
          <p class="role-tab-gate" role="status" data-key-route-refusal="">
            {strings.core.keyRouteRefusal(
              reason().path,
              reason().vendor,
              reason().host,
            )}
          </p>
        )}
      </Show>
      <Show when={firstWarning()}>
        {(line) => (
          <>
            <span class="visually-hidden" role="status">
              {line().words}
            </span>
            <button
              type="button"
              class="quiet role-warning"
              data-tone={line().tone}
              title={line().words}
              onClick={openDetails}
            >
              <span>{line().words}</span>
              <Show when={warnings().length > 1}>
                <bdi>+{warnings().length - 1}</bdi>
              </Show>
            </button>
          </>
        )}
      </Show>
      <Show when={folded()}>
        {restoreNote()}
        <Show when={!managedInForm()}>{versionNote()}</Show>
        <Show when={!props.compact}>{roleNotes()}</Show>
      </Show>
      <Show when={props.stoppedNotesMount} keyed fallback={launchNotes()}>
        {(mount) => (
          <Portal mount={mount}>
            {launchNotes()}
            <div class="stopped-account-status">
              {limitStatus()}
              {accountStatus()}
            </div>
          </Portal>
        )}
      </Show>
      {chargesDialog()}
      <Show when={props.terminal.state === "exited" && props.heldTask}>
        {(task) => (
          <div class="role-tab-limit">
            <p role="status">{strings.personStop.waiting(task())}</p>
          </div>
        )}
      </Show>
      <Show when={!props.stoppedNotesMount}>{limitStatus()}</Show>
      <LettersHeldLine
        terminal={props.terminal}
        client={props.controls.client()}
        busy={busyReason()}
        stop={{
          label: stopLabel(),
          reason: stopReason(),
          run: closeThen(stopAgent),
        }}
      />
      <Show when={props.controls.goOnRefusal(agent().role_id)}>
        {(error) => (
          <div
            class="press-answer"
            ref={goOnAnswer.place}
            onClick={goOnAnswer.again}
          >
            <StartError
              controls={props.controls}
              error={error()}
              texts={moveErrorText}
            />
          </div>
        )}
      </Show>
      {/* Without a connection there is nobody to ask again. */}
      <Show
        when={
          !props.sandbox && props.controls.client() && accountsRead().failed
        }
      >
        <FailedRead
          text={strings.wizard.agents.loadFailed}
          again={() => setAccountsAsked((count) => count + 1)}
        />
      </Show>
      <Show when={optionsOpen()}>
        <div
          ref={(element) => (optionsPanel = element)}
          class="role-options-popover"
          data-wide={replacing() ? "" : undefined}
          role="dialog"
          aria-label={optionsTitle()}
          onKeyDown={(event) => {
            // The forms close themselves; a lone field has no form to do it.
            if (event.key !== "Escape" || event.defaultPrevented) return;
            event.preventDefault();
            closeOptions();
          }}
        >
          <Switch>
            <Match
              when={
                panel() === "compaction" && canEditCompaction() && control()
              }
            >
              {(current) => (
                <RoleCompactionForm
                  projectId={props.controls.projectId()}
                  roleId={agent().role_id}
                  client={agent().client}
                  current={current()}
                  onClose={() => closeOptions()}
                />
              )}
            </Match>
            <Match when={panel() === "sandbox"}>
              <WorktreeSandboxField
                anchored
                value={props.controls.savedSandbox(agent().role_id)}
                busy={props.controls.busy()}
                saving={savingSetting()}
                capability={props.controls.worktreeSandbox()}
                change={(mode) =>
                  saveInWindow(() =>
                    props.controls.setSandbox(agent().role_id, mode),
                  )
                }
              />
            </Match>
            <Match when={panel() === "language" && showLanguage()}>
              <AnswerLanguageField
                anchored
                value={saved().language}
                busy={props.controls.busy()}
                saving={savingSetting()}
                note={languageNote()}
                change={(language) =>
                  saveInWindow(() =>
                    props.controls.setProfile(agent().role_id, {
                      answer_language: language,
                    }),
                  )
                }
              />
            </Match>
            <Match when={panel() === "permission"}>
              <PermissionField
                anchored
                client={agent().client}
                value={saved().permission}
                busy={props.controls.busy()}
                saving={savingSetting()}
                note={permissionNote()}
                folderTrustOff={props.controls.folderTrustOff()}
                clientPrompts={clientPrompts()}
                change={(permission) =>
                  saveInWindow(() =>
                    props.controls.setProfile(agent().role_id, { permission }),
                  )
                }
              />
            </Match>
            <Match when={panel() === "client"}>
              <RoleClientField
                chosen={props.controls.savedClient(agent().role_id)}
                present={agent().client}
                planAtLimit={accountPlan.atLimit()}
                busy={props.controls.busy()}
                saving={savingSetting()}
                change={(chosen) =>
                  saveInWindow(() =>
                    props.controls.setProfile(agent().role_id, {
                      client_chosen: chosen,
                    }),
                  )
                }
              />
            </Match>
            <Match when={panel() === "recovery"}>
              <RecoveryForm
                roleId={agent().role_id}
                client={agent().client}
                projectId={props.controls.projectId()}
                title={title()}
                onClose={() => closeOptions()}
              />
            </Match>
            <Match when={replacing()}>
              <HandoverPanel
                draft={replaceDraft}
                terminal={props.terminal}
                controls={props.controls}
                sandbox={props.sandbox}
                worktreeSandbox={
                  <WorktreeSandboxField
                    anchored
                    value={
                      replacementSandbox() ??
                      props.controls.savedSandbox(agent().role_id)
                    }
                    busy={props.controls.busy()}
                    capability={props.controls.worktreeSandbox()}
                    linked={linkedCheckout()}
                    fixedCheckout
                    change={setReplacementSandbox}
                  />
                }
                answerLanguage={(client, clientPrompts) => (
                  <RoleProfileFields
                    anchored
                    client={client()}
                    showLanguage={showLanguage()}
                    language={shownLanguage(
                      client(),
                      saved().language,
                      replacementLanguage(),
                    )}
                    permission={shownPermission(
                      client(),
                      saved().permission,
                      replacementPermission(),
                    )}
                    busy={props.controls.busy()}
                    folderTrustOff={props.controls.folderTrustOff()}
                    clientPrompts={clientPrompts()}
                    changeLanguage={setReplacementLanguage}
                    changePermission={setReplacementPermission}
                  />
                )}
                blocked={inPanel(
                  () =>
                    busyReason() ??
                    replaceSandboxBlock() ??
                    (pending() ? strings.handover.asking : undefined),
                )}
                resumeReason={inPanel(resumeReason)}
                currentAccount={currentAccount}
                accountFieldId={replaceAccountId}
                refusal={formRefusal()}
                planOffered={pressedForm() && planOffered()}
                onClose={() => closeOptions()}
                onSubmit={replace}
                onAccountChange={() => setPending(undefined)}
                ref={(element) => (optionsForm = element)}
              />
            </Match>
            <Match when={moving()}>
              <form
                class="core-form role-tab-settings"
                aria-label={text.moveAction}
                ref={(element) => {
                  optionsForm = element;
                  requireFreshEnter(element);
                }}
                onPointerDown={press.begin}
                onKeyDown={(event) => {
                  if (event.key !== "Escape" || event.defaultPrevented) return;
                  event.preventDefault();
                  closeOptions();
                }}
                onSubmit={(event) => {
                  event.preventDefault();
                  const answer = movePreview();
                  if (!answer || warningIsNew()) return;
                  if (blurredPress()) return;
                  if (pressedMoveTerms() !== moveTerms()) return;
                  const relied = moveVerified(answer)
                    ? { expect_billing_route_verified: true }
                    : {};
                  const request = moveRequest();
                  guarded(text.moveApply, (at) => {
                    if (request !== moveRequest() || movePreview() !== answer)
                      return;
                    pressIn("move");
                    props.controls.moveAccount(
                      {
                        terminal_id: props.terminal.id,
                        expect_generation: at.expect_generation,
                        to_account_id: answer.of,
                        ...relied,
                      },
                      () => {
                        if (moving()) closeOptions();
                      },
                      (error) => {
                        if (
                          answer === movePreview() &&
                          answer.of === refusedForBilling(error)
                        )
                          setRefusedBilling(answer);
                        if (moving()) focusOptions();
                      },
                    );
                  })();
                }}
              >
                <div class="single-agent-start-head">
                  <h5>
                    <button
                      type="button"
                      class="role-options-title"
                      aria-expanded="true"
                      onClick={() => closeOptions()}
                    >
                      {text.moveAction}
                    </button>
                  </h5>
                  <button
                    type="button"
                    class="icon-button quiet"
                    title={text.closeOptions}
                    aria-label={text.closeOptions}
                    onClick={() => closeOptions()}
                  >
                    <span aria-hidden="true">×</span>
                  </button>
                </div>
                <div class="single-agent-fields">
                  <div class="single-agent-field">
                    <label for={moveToId}>{text.moveTo}</label>
                    <Dropdown
                      anchored
                      id={moveToId}
                      label={text.moveTo}
                      value={moveChoice()}
                      options={moveTargets().map((account) => ({
                        value: account.id,
                        label: account.label,
                      }))}
                      disabled={props.controls.busy()}
                      onChange={(account) => {
                        // A question asked about another target is over.
                        setPending(undefined);
                        setMoveTo(account);
                      }}
                    />
                  </div>
                </div>
                <Show
                  when={
                    agent().client === "claude_code" &&
                    moveTargets().find(({ id }) => id === moveChoice())
                  }
                >
                  {(account) => (
                    <p class="role-tab-notice">
                      {text.moveClaudeCopy(account().label)}
                    </p>
                  )}
                </Show>
                <Show when={losesLine()}>
                  <p class="role-tab-notice" role="status">
                    {text.moveUnsentLoss}
                  </p>
                </Show>
                <Show when={shownMoveBilling()}>
                  {(billing) => (
                    <p
                      id={moveBillingId}
                      class="role-tab-notice"
                      role="status"
                      style={{
                        visibility: billing().visible ? "visible" : "hidden",
                      }}
                    >
                      {billing().status}
                    </p>
                  )}
                </Show>
                <Show when={billingUnverified()}>
                  <Show
                    when={billingUnread()}
                    fallback={
                      <p class="role-tab-notice role-launch-cost" role="status">
                        {text.moveBillingWarning}
                      </p>
                    }
                  >
                    <FailedRead
                      text={text.moveBillingUnread}
                      again={
                        canAskBilling()
                          ? () => {
                              setBillingAsked((count) => count + 1);
                              // The button goes with the refusal.
                              focusOptions();
                            }
                          : undefined
                      }
                    />
                  </Show>
                </Show>
                {refusedHere()}
                {restartedHere()}
                <div class="core-form-actions">
                  <button
                    type="submit"
                    class="primary"
                    disabled={Boolean(pending() || moveReason())}
                    aria-describedby={
                      shownMoveBilling() ? moveBillingId : undefined
                    }
                    aria-disabled={
                      !movePreview() || shownMoveBilling() || warningIsNew()
                        ? "true"
                        : undefined
                    }
                    onKeyDown={press.key}
                  >
                    {text.moveApply}
                  </button>
                  <button
                    type="button"
                    class="quiet"
                    onClick={() => closeOptions()}
                  >
                    {text.cancel}
                  </button>
                </div>
              </form>
            </Match>
          </Switch>
          {/* The move window and the replacement form say these above their own buttons. */}
          <Show when={!moving() && !replacing()}>
            {refusedHere()}
            {restartedHere()}
          </Show>
          {confirmation()}
        </div>
      </Show>
      <Show when={agent().notes.includes("ownership_question")}>
        <p class="role-tab-gate" role="status">
          {text.copyQuestion}
        </p>
      </Show>
      <Show when={agent().notes.includes("ownership_delivery_unconfirmed")}>
        <p class="role-tab-gate" role="status">
          {text.copyDeliveryUnconfirmed}
        </p>
      </Show>
      <Show when={foundCopy()}>
        {(found) => (
          <div class="role-tab-limit">
            <button
              type="button"
              class="ov-button"
              aria-describedby={copyTime}
              disabled={props.controls.busy()}
              ref={requireFreshEnter}
              onClick={() => {
                const { copy, request } = found();
                if (request !== copyRole() || props.controls.busy()) return;
                setCopyFailure(undefined);
                props.controls.mutateRole(
                  "agent.start",
                  {
                    project_id: props.controls.projectId(),
                    role: { key: request.key },
                    client: "claude_code",
                    resume_past: copy.session,
                  },
                  undefined,
                  () => setCopyFailure(props.controls.action.error()),
                );
              }}
            >
              {text.continueOwnershipCopy}
            </button>
            <p id={copyTime}>
              {text.ownershipCopyLastMessage(found().copy.last_message_at)}
            </p>
            <Show when={copyFailure()}>
              {(failure) => (
                <StartError controls={props.controls} error={failure()} />
              )}
            </Show>
          </div>
        )}
      </Show>
      <Show when={props.terminal.return_stop_pending}>
        <p class="role-tab-gate" role="status">
          {text.returnStopPending}
        </p>
      </Show>
      <Show when={!props.stoppedNotesMount}>{accountStatus()}</Show>
      <Show when={roleHandover()}>
        {(current) => (
          <HandoverStatus
            handover={current()}
            terminal={props.terminal}
            controls={props.controls}
            showLanguage={showLanguage()}
            resumeReason={resumeReason}
            onResume={relaunches(
              text.resume,
              "resume",
              undefined,
              shownForResume,
            )}
          />
        )}
      </Show>
      <Show when={!pressedForm()}>{handoverRefusal(handoverAnswer.place)}</Show>
      <Show when={!optionsOpen()}>{confirmation()}</Show>
      <Show when={restarted() === "page"}>
        <p class="role-tab-notice" role="status">
          {text.restartedMeanwhile}
        </p>
      </Show>
      <Show when={removing()}>
        <div class="core-confirm role-tab-remove">
          <p>
            {agent().client
              ? text.removeConfirmFor(strings.accounts.clients[agent().client])
              : text.removeConfirm}
            <Show
              when={
                !props.single &&
                props.controls.roleControl() &&
                onlyPm(props.controls.projectRoles() ?? [], agent().role_id)
              }
            >
              {" "}
              {text.lastPm}
            </Show>
          </p>
          <button
            type="button"
            class="danger"
            disabled={Boolean(busyReason())}
            onClick={() => {
              props.controls.mutateRole("role.remove", {
                role_id: agent().role_id,
              });
              setRemoving(false);
            }}
          >
            {text.remove}
          </button>
          <button
            type="button"
            class="quiet"
            onClick={() => setRemoving(false)}
          >
            {text.cancel}
          </button>
        </div>
      </Show>
      <RefusedStartRows
        controls={props.controls}
        lines={props.terminal.refused_starts}
        running={props.terminal.state === "running"}
        stoppedStartSlot={(refusalId) => (
          <Show
            when={refusalId() === stoppedRefusalId() ? refusalId() : undefined}
            keyed
          >
            {(id) => {
              let mount: HTMLDivElement | undefined;
              onCleanup(() =>
                setRefusalStart((placement) =>
                  placement?.mount === mount ? undefined : placement,
                ),
              );
              return (
                <div
                  ref={(element) => {
                    mount = element;
                    setRefusalStart({ id, mount: element });
                  }}
                />
              );
            }}
          </Show>
        )}
      />
      {props.launchers}
      {props.viewSwitch?.()}
    </section>
  );
  return { header, startLine };
}

export function RoleAction(props: {
  label: string;
  accessibleName?: string;
  shortLabel?: string;
  reason?: string;
  /** Disable the row temporarily without replacing a lasting explanation. */
  busyDescription?: string;
  /** Greyed for a reason said elsewhere, which `describedBy` names. */
  unavailable?: boolean;
  /** Keeps a running action focusable until its row can move focus. */
  keepFocus?: boolean;
  danger?: boolean;
  buttonRef?: (element: HTMLButtonElement) => void;
  /** A launch can spend, even if its current account can change before the next press. */
  freshEnter?: boolean;
  singleClick?: boolean;
  run?: (event: MouseEvent & { currentTarget: HTMLButtonElement }) => void;
  onPointerDown?: (event: PointerEvent) => void;
  onKeyDown?: (event: KeyboardEvent) => void;
  primary?: boolean;
  /** A primary action that nothing calls for: quiet, in the same place. */
  settled?: boolean;
  expanded?: boolean;
  /** Shown as a button: the reason is its tooltip, read as its description. */
  compact?: boolean;
  /** Drawn before the label. */
  icon?: JSX.Element;
  /** An element on the page that also describes the action. */
  describedBy?: string;
  /** What running it will do, said under the label while no reason is. */
  hint?: string;
  /** Additional information about the enabled action. */
  hintNote?: string;
  /** A charge line the menu left room for when it opened. */
  hintNoteRoom?: string;
  /** Other starts on the same account can refer to this note. */
  hintNoteId?: string;
  /** A reason on its own line above an enabled action's hint. */
  hintLead?: string;
  /** The longest hint that may still come while the menu is open. */
  room?: string;
  /** Draws a compact action's reason under it, not in its tooltip. */
  showReason?: boolean;
  /** Keeps the reason accessible while a visible progress message answers. */
  hideReason?: boolean;
}) {
  const reason = createUniqueId();
  const ownHintNoteId = createUniqueId();
  const hintNoteId = () => props.hintNoteId ?? ownHintNoteId;
  const disabled = () => Boolean(props.reason) || props.unavailable;
  const hintNote = () => (!disabled() ? props.hintNote : undefined);
  const detail = () => props.reason ?? props.hint;
  const line = () =>
    props.hintLead
      ? [props.hintLead, detail()].filter(Boolean).join("\n")
      : detail();
  const drawn = () => !props.hideReason && (!props.compact || props.showReason);
  // The longest line of this opening keeps its room, so the rows below stay
  // put while a reason comes and goes (ADE-281 B9). A line the core still owes
  // has its room from the start (ADE-550).
  const kept = createMemo((last: string = "") =>
    [line() ?? "", props.room ?? ""].reduce(
      (longest, each) => (each.length > longest.length ? each : longest),
      last,
    ),
  );
  const accessibleLabel = () =>
    props.accessibleName ??
    (props.shortLabel || (props.compact && props.icon)
      ? props.label
      : undefined);
  const busyId = createUniqueId();
  const description = () =>
    props.busyDescription
      ? busyId
      : [
          line() ? reason : undefined,
          hintNote() ? hintNoteId() : undefined,
          props.describedBy,
        ]
          .filter(Boolean)
          .join(" ") || undefined;
  return (
    <div class="role-tab-action">
      <button
        type="button"
        ref={(element) => {
          props.buttonRef?.(element);
          if (props.freshEnter) requireFreshEnter(element);
        }}
        class={
          props.primary && !props.settled
            ? "primary"
            : props.danger
              ? "danger"
              : "quiet"
        }
        data-settled={props.settled ? "" : undefined}
        title={
          props.busyDescription ??
          (drawn() || props.hideReason ? undefined : props.reason) ??
          accessibleLabel()
        }
        aria-label={accessibleLabel()}
        disabled={
          Boolean(props.busyDescription) || (!props.keepFocus && disabled())
        }
        aria-disabled={props.keepFocus && disabled() ? "true" : undefined}
        // ADE-1238: disabled either way, for the styles that would otherwise
        // ask `:disabled` of every button on the page (global-roster.css).
        data-disabled={props.busyDescription || disabled() ? "" : undefined}
        aria-describedby={description()}
        aria-expanded={
          props.expanded === undefined
            ? undefined
            : props.expanded
              ? "true"
              : "false"
        }
        onPointerDown={props.onPointerDown}
        onKeyDown={props.onKeyDown}
        onClick={(event) => {
          if (props.singleClick && event.detail > 1) return;
          if (!props.busyDescription && !disabled()) props.run?.(event);
        }}
      >
        {props.icon}
        <span class="role-action-label">{props.shortLabel ?? props.label}</span>
      </button>
      <Show when={props.busyDescription}>
        <span class="visually-hidden" id={busyId}>
          {props.busyDescription}
        </span>
      </Show>
      <Show when={line() || (!props.compact && kept())}>
        <small
          id={reason}
          class={drawn() ? "role-action-reason" : "visually-hidden"}
          data-kept={kept()}
        >
          <span>
            <Show when={props.hintLead} fallback={detail()}>
              <span class="role-action-hint-lead">{props.hintLead}</span>{" "}
              <span>{detail()}</span>
            </Show>
          </span>
        </small>
      </Show>
      <Show when={hintNote() || props.hintNoteRoom}>
        <small
          id={hintNoteId()}
          class="role-action-reason role-launch-cost"
          data-kept={props.hintNoteRoom}
          aria-hidden={hintNote() ? undefined : "true"}
        >
          <span>{hintNote()}</span>
        </small>
      </Show>
    </div>
  );
}
