import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  lazy,
  onCleanup,
  onSettled,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { useConsentRoute } from "../actions/consent-route";
import { createChangeEffect } from "../on-change";
import type { CoreActions } from "../data/projects-source";
import type { Args, Result } from "../ipc/wire";
import { CoreError, prepareOperation, type CoreClient } from "../ipc/client";
import type {
  Common_AccountClient,
  Common_AccountMove,
  Common_AdapterHandover,
  Common_AdapterRole,
  Common_Terminal,
} from "../ipc/wire.generated";
import { ClientMark, ClientName } from "../clients/ClientMark";
import { Dropdown } from "../shell/Dropdown";
import { MoreMenu } from "../shell/MoreMenu";
import { ChevronDown, PlusIcon, StopIcon } from "../shell/icons";
import { createReplaceDraft } from "./start-draft";
import {
  OwnerAttachments,
  type AttachmentInsert,
  type AttachmentPaste,
} from "../terminal/OwnerAttachments";
import { submittedAt } from "../terminal/submitted";
import { awaitsFirstMessage, takesOver } from "../data/projects-source";
import { requireFreshEnter } from "../shell/press";
import { strings } from "../strings";
import {
  agentClients,
  agentLaunchError,
  agentLaunchRequest,
  agentPrograms,
  agents,
  clientNames,
  runningAgent,
  terminalAgent,
  terminalClient,
  terminalName,
  type AgentProgram,
} from "../terminal/agents";
import {
  StartAccounts,
  TabAccountsMenu,
  createStarts,
  startHint,
} from "../accounts/StartAccounts";
import { useRoleAccountPlan } from "../accounts/AccountPlanStatus";
import { DialoguePane, type DialogueBlock } from "../dialogue/DialoguePane";
import {
  ManagedComposer,
  type ManagedActivity,
} from "../dialogue/ManagedComposer";
import {
  dialogueModeLabel,
  dialogueModes,
  dialogueQueue,
} from "../dialogue/mode-switch";
import { PreviousMessages } from "../dialogue/PreviousMessages";
import { createWide, WIDE_QUERY } from "../dialogue/wide";
import { offersTasks } from "../team/core-team-source";
import { AgentLettersSection } from "./AgentLetters";
import { TerminalSessionDialog } from "./PastSessions";
import {
  newRoleProfile as newRoleValues,
  type RoleProfileValues,
} from "./role-permission";
import {
  createAction,
  createAnswerView,
  Progress,
  useCore,
  type AnswerView,
} from "./parts";
import { moveErrorText, withMove, type Moves } from "./moves";
import { newerHandover, unfinished } from "./handover";
import {
  ManagedLaunchNotice,
  RoleAction,
  RoleTabHeader,
  TerminalDialogueButton,
  accountLimitLabel,
  roleStateLabel,
  stoppedThresholdAccount,
} from "./RoleTabHeader";
import type { RoleTask } from "./CoreRoster";
import { useRoleRecovery } from "./RoleControl";
import type { RolePlaces } from "./RolePlace";
import {
  accountCostHint,
  conversationPayerWarning,
  type AttemptedLaunch,
} from "./launch-account";
import {
  fullLimitRefusal,
  useFullLimitConfirmation,
} from "./FullLimitConfirmation";
import {
  namedPressChargeAccount,
  readNamedPressCharges,
} from "./launch-charge-check";
import { createResolutionRetry, type ShownResolution } from "./legacy-launch";
import { startInPlace, type GivesPlace } from "./sent-role";
import { StartError } from "./StartError";
import { codexAsksAboutHooks } from "./hook-status";
import { CodexStartActions } from "../waiting/CodexStartRow";
import { useWaiting } from "../waiting/waiting";
import { endedUnreported } from "./ended-unreported";
import { handedIn, handedInRound, handedInTitle } from "./handed-in";
import {
  arriving,
  focusQuietly,
  noteMove,
  revealQuietly,
} from "../actions/arrival";
import { terminalsHosts, whenTrue, type TerminalsHost } from "../actions/hosts";
import { isRendered } from "../format";
import { COMPACT_TERMINALS, createMedia, PHONE_QUERY } from "../shell/phone";
import { projectScroller } from "../shell/project-scroller";

const TerminalView = lazy(async () => ({
  default: (await import("../terminal/view")).TerminalView,
}));
const TerminalTranscript = lazy(async () => ({
  default: (await import("../terminal/Transcript")).TerminalTranscript,
}));
const TerminalExitLine = lazy(async () => ({
  default: (await import("../terminal/Transcript")).TerminalExitLine,
}));
const text = strings.terminal;
const roleViews = ["terminal", "dialogue"] as const;
const managedRoleViews = ["dialogue", "letters"] as const;
const teamRoleViews = ["terminal", "dialogue", "letters"] as const;
type RoleView = (typeof roleViews)[number] | "letters";
/** From when a start is said to go on by itself. */
const START_LATE_MS = 2_000;
const MODE_SWITCH_WAIT_MS = 5_000;

type ModeSession = {
  terminalId: string;
  generation: number;
  session: string;
};

type ModeSwitch = ModeSession & {
  thresholdAccount?: string;
  client: CoreClient;
  managed: boolean;
  running: boolean;
  arrival: ModeArrival;
  after?: ManagedActivity["status"];
} & (
    | { phase: "waiting" }
    | {
        phase: "sent";
        resumed: (
          terminal: Common_Terminal,
          managed: boolean,
          arrival?: ModeArrival,
        ) => void;
      }
  );

function stoppedRoleLabel(terminal: Common_Terminal) {
  const exit = terminal.exit;
  if (!exit) return text.stoppedRole.stopped;
  if (exit.reason === "exited") {
    const status = exit.status;
    if (status.kind === "unix_signal")
      return text.stoppedRole.signal(status.name ?? String(status.signal));
    if ("code" in status && status.code !== 0)
      return text.stoppedRole.code(status.code);
  }
  if (exit.reason === "spawn_failed" || exit.reason === "core_crash")
    return text.stoppedRole.failed;
  return text.stoppedRole.at(exit.at);
}

function revealStoppedCard(card: HTMLElement) {
  const scroller = projectScroller();
  if (!scroller || !card.isConnected) return;
  const style = getComputedStyle(scroller);
  const space =
    scroller.clientHeight -
    (parseFloat(style.scrollPaddingBlockStart) || 0) -
    (parseFloat(style.scrollPaddingBlockEnd) || 0);
  const start = card.querySelector(".role-tab-action > button");
  const output = card.querySelector(":scope > button");
  // A late font can wrap Show output below Start and Continue in Dialogue.
  // Only reserve a row while those buttons still share the first one.
  const pendingWrap =
    document.fonts.status === "loading" &&
    card.querySelector(".dialogue-mode-buttons > button") &&
    start &&
    output &&
    output.getBoundingClientRect().top < start.getBoundingClientRect().bottom;
  card.toggleAttribute("data-pending-wrap", Boolean(pendingWrap));
  const room = parseFloat(getComputedStyle(card).scrollMarginBlockEnd);
  const target =
    card.getBoundingClientRect().height + room <= space ? card : start;
  revealQuietly(target, {
    block: "nearest",
    inline: "nearest",
    behavior: "instant",
  });
  card.removeAttribute("data-pending-wrap");
}

function StoppedCard(props: {
  terminal: Common_Terminal;
  client: CoreClient | undefined;
  transcript: string | undefined;
  expanded: boolean;
  disabled: boolean;
  onToggle: () => void;
  buttonRef: (element: HTMLButtonElement) => void;
  startRef: (element: HTMLDivElement | undefined) => void;
  notesRef: (element: HTMLDivElement | undefined) => void;
}) {
  onCleanup(() => {
    props.startRef(undefined);
    props.notesRef(undefined);
  });
  const recovery = useRoleRecovery(() => props.terminal.agent?.role_id);
  const failedGeneration = () => {
    const { exit, agent, id, generation } = props.terminal;
    if (!agent || exit?.reason !== "exited") return;
    const { status } = exit;
    if (
      status.kind === "unix_signal" ||
      ("code" in status && status.code !== 0)
    )
      return `${id}:${generation}`;
  };
  const hand = () => handedIn(props.terminal, recovery());
  /** After a hand-in it comes before «Запустить», else after it. */
  const transcriptButton = () => (
    <button
      type="button"
      class="quiet"
      ref={(element) => props.buttonRef(element)}
      aria-expanded={props.expanded ? "true" : "false"}
      aria-controls={props.transcript}
      disabled={props.disabled}
      onClick={() => props.onToggle()}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || !props.expanded) return;
        event.preventDefault();
        event.stopPropagation();
        props.onToggle();
      }}
    >
      {props.expanded ? text.transcript.hide : text.transcript.show}
    </button>
  );
  return (
    <div class="stopped-role">
      <p role="status">
        <Show when={hand()} fallback={stoppedRoleLabel(props.terminal)}>
          {(done) => handedInTitle(done())}
        </Show>
      </p>
      <Show when={hand()}>
        {(done) => (
          <>
            <time class="stopped-role-round" datetime={done().at}>
              {handedInRound(done())}
            </time>
            <Show when={!done().dispatch_queued && !done().person_stop}>
              <p class="stopped-role-note">{text.handedIn.quiet}</p>
            </Show>
          </>
        )}
      </Show>
      <Show when={props.client} keyed>
        {(client) => (
          <Show when={failedGeneration()} keyed>
            {(_generationKey) => (
              <TerminalExitLine
                client={client}
                terminalId={props.terminal.id}
                generation={props.terminal.generation}
                name={props.terminal.agent!.client}
              />
            )}
          </Show>
        )}
      </Show>
      <Show when={!hand() && props.terminal.exit?.at}>
        {(at) => (
          <Show
            when={
              stoppedRoleLabel(props.terminal) !== text.stoppedRole.at(at())
            }
          >
            <time datetime={at()}>{text.stoppedRole.at(at())}</time>
          </Show>
        )}
      </Show>
      <Show
        when={
          props.terminal.exit?.reason === "core_crash" &&
          recovery()?.state === "idle"
        }
      >
        <p class="stopped-role-note">{text.stoppedRole.unrecordedExit}</p>
      </Show>
      <Show when={endedUnreported(props.terminal.agent)}>
        {(line) => (
          <p class="ended-unreported" role="status">
            {line()}
          </p>
        )}
      </Show>
      <Show when={hand()}>{transcriptButton()}</Show>
      <div ref={(element) => props.startRef(element)} />
      <Show when={!hand()}>{transcriptButton()}</Show>
      <div class="stopped-role-notes" ref={props.notesRef} />
    </div>
  );
}

type ModeArrival = { viewRevision: number; from: StartPlace };

type ModeRelaunch = {
  resumed: (
    result: Result<"agent.relaunch">,
    managed: boolean,
    arrival?: ModeArrival,
  ) => void;
  settled: (idleRefused: boolean) => void;
};

type ManagedLaunch =
  | {
      op: "agent.start";
      args: Args<"agent.start">;
      /** What the form that started it does once the role runs. */
      onSuccess?: (result: Result<"agent.start">) => void;
    }
  | {
      op: "agent.relaunch";
      args: Args<"agent.relaunch">;
      mode?: ModeRelaunch;
    };

type StartedTerminal = Pick<Common_Terminal, "id" | "generation">;
type LaunchAttempt = AttemptedLaunch & {
  /** Set when this start settles. Null means it returned no terminal. */
  startedTerminal?: StartedTerminal | null;
};

/** A replacement or its answer on its way to the core, or the last refusal. */
type HandoverWork = {
  running: boolean;
  error?: unknown;
  attempted?: Extract<AttemptedLaunch, { op: "agent.relaunch" }>;
};

type ManagedRefusal = {
  reason: "client_version" | "package_unavailable";
  resume: boolean;
  /** ADE-266 (PM 12:04 b): why the package could not be prepared. */
  failure?: string;
};

/** The `code` of the package failure the core names in its refusal. */
function failureCode(value: unknown): string | undefined {
  if (typeof value !== "object" || value === null || !("code" in value))
    return undefined;
  return typeof value.code === "string" ? value.code : undefined;
}

/** Where a person was as they started an agent. */
type StartPlace = { element: Element | null; dialogs: ReadonlySet<Element> };

/** An agent a person started in this window, and where they were then. */
type StartedAgent = { id: string; generation: number; from: StartPlace };

const chosenClient = (roles: readonly Common_AdapterRole[], key: string) =>
  roles.find((role) => role.key === key || role.id === key)?.control
    ?.chosen_client;

function startPlace(): StartPlace {
  const element = document.activeElement;
  const place: StartPlace = {
    element,
    dialogs: new Set(document.querySelectorAll("dialog[open]")),
  };
  // The page's terminals share one input. Whoever starts an agent from it
  // with the palette and then comes back to type is not waiting for the agent.
  if (element?.matches("input, textarea")) {
    const left = () => {
      // The window losing the focus keeps the element active.
      if (document.activeElement === element) return;
      place.element = null;
      element.removeEventListener("blur", left);
    };
    element.addEventListener("blur", left);
  }
  return place;
}

/**
 * The person is no longer where the start left them: on what started the
 * agent or in its dialog, on nothing, or on the heading of «Терминалы», where
 * the palette puts the focus; or they have opened a dialog or a menu since.
 */
function movedOn({ element, dialogs }: StartPlace): boolean {
  if (
    [...document.querySelectorAll("dialog[open]")].some(
      (dialog) => !dialogs.has(dialog),
    ) ||
    // Safari gives a pressed button no focus, so an open menu is looked for.
    document.querySelector(
      ".more-menu-list:not([hidden]), .role-tab-menu:not([hidden])",
    )
  )
    return true;
  const active = document.activeElement;
  return (
    active !== null &&
    active !== document.body &&
    active !== element &&
    ![...dialogs].some((dialog) => dialog.contains(active)) &&
    !active.matches(".project-terminals > h4") &&
    isRendered(active)
  );
}

/** A window of a role's header other than the replacement form. */
type WindowForm = "move" | "setting";

export function createProjectTerminals(
  core: CoreActions,
  projectId: () => string,
  /** What stands in the open «Заменить агента». */
  replaceDraft = createReplaceDraft(),
) {
  const askFullLimit = useFullLimitConfirmation();
  let mounted = true;
  onCleanup(() => {
    mounted = false;
    fullLimitQuestion()?.abort.abort();
  });
  const route = new URLSearchParams(location.search);
  const [chosen, setChosen] = createSignal(
    route.get("project") === projectId()
      ? (route.get("terminal") ?? undefined)
      : undefined,
  );
  const [chosenWorktree, setWorktree] = createSignal("");
  // Keep an explicit view across resizes and while the project remains open.
  const [explicitRoleView, writeRoleView] = createSignal<RoleView>();
  let viewBeforeLetters: (typeof roleViews)[number] | undefined;
  let roleViewRevision = 0;
  const setRoleView = (view: RoleView | undefined) => {
    const previous = explicitRoleView();
    if (previous === view) return;
    if (view === "letters" && previous !== "letters")
      viewBeforeLetters = previous;
    roleViewRevision += 1;
    writeRoleView(view);
  };
  const leaveLetters = () => {
    if (explicitRoleView() === "letters") setRoleView(viewBeforeLetters);
  };
  const revealTerminal = () => {
    if (window.matchMedia(WIDE_QUERY).matches) leaveLetters();
    else setRoleView("terminal");
  };
  const modeArrival = (): ModeArrival => ({
    viewRevision: roleViewRevision,
    from: startPlace(),
  });
  const sameModeView = (arrival: ModeArrival) =>
    roleViewRevision === arrival.viewRevision;
  const [verifyingMode, setVerifyingMode] = createSignal<ModeSession>();
  const watchModeVerification = (
    source: ModeSession,
    result: Common_Terminal,
  ) => {
    if (
      result.id !== source.terminalId ||
      result.generation !== source.generation + 1 ||
      result.agent?.session.id !== source.session
    )
      return false;
    setVerifyingMode({
      terminalId: source.terminalId,
      generation: result.generation,
      session: source.session,
    });
    return true;
  };
  const checkingMode = (tab: Common_Terminal | undefined) => {
    const verification = verifyingMode();
    return (
      verification &&
      tab &&
      tab.id === verification.terminalId &&
      tab.generation === verification.generation &&
      (tab.state === "starting" || tab.state === "running") &&
      tab.agent?.session.id === verification.session &&
      tab.agent.session.verification === "pending"
    );
  };
  const [activity, setActivity] = createSignal<
    "creating" | "launching" | "closing" | "changingRole" | "startingRole"
  >("creating");
  const [fullLimitQuestion, setFullLimitQuestion] = createSignal<{
    abort: AbortController;
    client: CoreClient;
    project: string;
  }>();
  const awaitingFullLimit = () => Boolean(fullLimitQuestion());
  const [attemptedAgent, setAttemptedAgent] = createSignal<AgentProgram>();
  const [managedLaunch, setManagedLaunch] = createSignal<ManagedLaunch>();
  // ADE-485: the last start or relaunch, which a refusal about its account offers to send again by
  // the plan, and the role whose person then asked for another account.
  const [attemptedLaunch, publishAttemptedLaunch] =
    createSignal<AttemptedLaunch>();
  // Palette Start reads the attempt during the row's click, before Solid may
  // publish the signal while an account refresh is pending.
  let currentLaunchAttempt: LaunchAttempt | undefined;
  const setAttemptedLaunch = (attempt: LaunchAttempt | undefined) => {
    currentLaunchAttempt = attempt;
    publishAttemptedLaunch(attempt);
  };
  const { retry: launchResolutionRetry, refresh: refreshLaunchResolution } =
    createResolutionRetry(() => core.accounts());
  const clearRosterAttempt = (roleId?: string) => {
    const attempt = attemptedLaunch();
    if (
      attempt?.op === "agent.relaunch" &&
      attempt.roster &&
      (roleId === undefined || roleId === attempt.args.role_id)
    )
      setAttemptedLaunch(undefined);
  };
  const [accountAsked, setAccountAsked] = createSignal<string>();
  const [detailsAsked, setDetailsAsked] = createSignal<string>();
  // ADE-529: the refusal of a restart after a limit, shown where it was pressed.
  const [goOnRefused, setGoOnRefused] = createSignal<{
    roleId: string;
    error: unknown;
  }>();
  // ADE-582: the refusal of a role's start, shown under its row.
  const [startRefused, setStartRefused] = createSignal<{
    key: string;
    error: unknown;
  }>();
  // ADE-515: the refusal of a role's restart or removal, shown where the role is.
  const [roleRefused, setRoleRefused] = createSignal<{
    op: "agent.relaunch" | "role.remove";
    roleId: string;
    error: unknown;
  }>();
  // ADE-506: only the starts a person makes here set it. Recovery, a move, a
  // handover, another agent and another window start agents without it.
  const [startedAgent, setStartedAgent] = createSignal<StartedAgent>();
  /**
   * The reply of a person's start, read before the page changes: a change of
   * tab can remove the field they moved to. One they type in here keeps its
   * tab, since the terminals share one input and the next key would go to the
   * agent; its own tab waits for them.
   */
  function showStarted(started: StartedAgent) {
    const moved = movedOn(started.from);
    const typing =
      moved &&
      document.activeElement?.matches(
        `[data-project-page="${projectId()}"] .project-terminals :is(input, textarea)`,
      );
    if (!typing) {
      setChosen(started.id);
      leaveLetters();
    }
    setStartedAgent(moved ? undefined : started);
  }
  const pageAction = createAction(core);
  const action = {
    ...pageAction,
    clear() {
      pageAction.clear();
      clearRosterAttempt();
    },
  };
  const [chargeCheck, setChargeCheck] = createSignal<() => boolean>();
  const checkingCharges = () => action.running() && Boolean(chargeCheck()?.());
  const client = () => core.terminalClient();
  createEffect(
    () => {
      const question = fullLimitQuestion();
      return question &&
        (question.client !== client() || question.project !== projectId())
        ? question.abort
        : undefined;
    },
    (abort) => abort?.abort(),
  );
  // Read at once from what the core published: the checkout choice never
  // waits on a request, and the terminal view does not wait on it.
  const worktrees = createMemo(() =>
    (core.worktrees(projectId()) ?? []).filter(
      (worktree) => worktree.location !== "main" && worktree.state === "ready",
    ),
  );
  const worktreeId = () => {
    const id = chosenWorktree();
    return id && worktrees().some((worktree) => worktree.id === id) ? id : "";
  };
  const terminals = createMemo(() =>
    core
      .terminals(projectId())
      .filter(
        (item) =>
          item.agent ||
          !terminalAgent(item) ||
          item.generation !== 1 ||
          (item.state !== "starting" && item.exit?.reason !== "spawn_failed"),
      ),
  );
  const terminal = createMemo(() => {
    const list = terminals();
    return (
      list.find((item) => item.id === chosen()) ??
      list.find((item) => item.state === "running") ??
      list[0]
    );
  });
  // Core updates can change the fallback without the person selecting a tab.
  const consentRoute = useConsentRoute(chosen);
  /**
   * Another window has the connection (ADE-748): nothing that acts is offered.
   * What was read last stays, so `client` alone does not say it.
   */
  const elsewhere = () => takesOver(core.connection()) !== null;
  /** False on a reconnect too, while `client` still holds the closed connection. */
  const connected = () => core.connection().state === "live";
  const busy = () => !client() || elsewhere() || action.running();
  /** A question to the person means that the core has answered, its charge check included. */
  const awaitsCore = () => busy() && !awaitingFullLimit();
  const roleTab = () => terminals().find((item) => item.agent);
  const roleAvailable = () =>
    client()?.welcome.features.includes("agents") ?? false;

  function managedRefusal(): ManagedRefusal | undefined {
    const error = action.error();
    if (!managedLaunch() || !(error instanceof CoreError)) return;
    const details = error.payload.details;
    if (details.what !== "managed_dialogue") return;
    const reason = details.reason;
    if (
      (error.code === "unsupported" && reason === "client_version") ||
      (error.code === "unavailable" && reason === "package_unavailable")
    )
      return {
        reason,
        resume: details.terminal_resume_supported !== false,
        failure: failureCode(details.failure),
      };
  }

  const verifyTerminalFallback = (
    source: Common_Terminal | undefined,
    session: Args<"agent.relaunch">["session"],
    result: Common_Terminal,
  ) => {
    const id = source?.agent?.session.id;
    if (
      source &&
      id &&
      session === "resume" &&
      result.agent?.notes.includes("managed_dialogue") === false
    ) {
      watchModeVerification(
        { terminalId: source.id, generation: source.generation, session: id },
        result,
      );
    }
  };

  function managedLaunchFor(tab?: Common_Terminal, roster?: true) {
    const launch = managedLaunch();
    if (!launch) return;
    if (launch.op === "agent.start") {
      if (tab) return;
    } else if (
      launch.args.role_id !== tab?.agent?.role_id ||
      launch.args.expect_generation !== tab?.generation
    ) {
      return;
    }
    if (awaitingFullLimit()) return;
    const refusal = managedRefusal();
    // One start at a time: until this one has its answer «Запустить» is off, as for any other start.
    if (action.running()) {
      const relaunch = launch.op === "agent.relaunch" ? launch : undefined;
      return {
        state: "preparing",
        /** While the core downloads the copy: starts the agent in its terminal and does not wait. */
        instead:
          relaunch && tab?.dialogue_downloading
            ? () => startInTerminalNow(relaunch, tab, roster)
            : undefined,
      } as const;
    }
    if (!refusal) return;
    // Terminal fallback changes the managed mode of the requested start.
    const canUseTerminal =
      launch.op === "agent.relaunch" || !launch.args.refusal_id;
    const session =
      launch.op === "agent.relaunch"
        ? refusal.resume
          ? launch.args.session
          : ("new" as const)
        : undefined;
    return {
      state: refusal.reason,
      session,
      failure: refusal.failure,
      startsNew:
        launch.op === "agent.relaunch" &&
        launch.args.session === "resume" &&
        !refusal.resume,
      // ADE-266 (PM 12:04 a, b): «Повторить» prepares the package again
      // with the same launch; a version the dialogue does not support has
      // nothing to retry.
      retry:
        refusal.reason === "package_unavailable"
          ? () => {
              if (launch.op === "agent.start") {
                mutateRole(launch.op, launch.args, launch.onSuccess);
              } else if (launch.mode) {
                relaunchMode(launch.args, launch.mode, modeArrival());
              } else {
                relaunch(launch.args, roster);
              }
            }
          : undefined,
      run: canUseTerminal
        ? () => {
            if (launch.op === "agent.start") {
              mutateRole(
                launch.op,
                { ...launch.args, managed: false },
                launch.onSuccess,
              );
            } else if (launch.mode && refusal.resume) {
              relaunchMode(
                { ...launch.args, managed: false },
                launch.mode,
                modeArrival(),
              );
            } else {
              const arrival = modeArrival();
              const fallbackSession = session ?? launch.args.session;
              const fallback = {
                ...launch.args,
                session: fallbackSession,
                managed: false,
              };
              if (launch.args.session === "resume" && fallbackSession === "new")
                delete fallback.expect_account_id;
              relaunch(fallback, roster, ({ terminal: result }) => {
                verifyTerminalFallback(tab, fallbackSession, result);
                if (sameModeView(arrival)) revealTerminal();
              });
            }
          }
        : undefined,
    } as const;
  }

  // The terminal launch goes out at once, beside the managed launch that
  // downloads its copy. The core lets one of them take the generation
  // (roles.rs, agent.relaunch checks it under the role lock). The managed run
  // is abandoned, so whatever it answers shows nothing, and its download
  // finishes in the background for next time. If it took the generation
  // first, the role runs with the Dialogue and this launch's refusal is
  // dropped too. Called while the managed run is busy, so it does not go
  // through mutateRole's guard.
  function startInTerminalNow(
    launch: Extract<ManagedLaunch, { op: "agent.relaunch" }>,
    source: Common_Terminal,
    roster?: true,
  ) {
    const connected = client();
    if (!connected || managedLaunch() !== launch) return;
    const focus = rememberFullLimitOpener();
    action.abandon();
    setManagedLaunch(undefined);
    launch.mode?.settled(false);
    setAttemptedAgent(undefined);
    const args: Args<"agent.relaunch"> = { ...launch.args, managed: false };
    setRelaunchActivity(args.role_id);
    if (roster) setAttemptedLaunch({ op: "agent.relaunch", args, roster });
    else if (
      currentLaunchAttempt?.op === "agent.relaunch" &&
      currentLaunchAttempt.roster
    )
      setAttemptedLaunch({ ...currentLaunchAttempt, roster: undefined });
    const attempted = attemptedLaunch();
    const clear = () => {
      if (roster && attemptedLaunch() === attempted)
        clearRosterAttempt(args.role_id);
    };
    const arrival = modeArrival();
    void action
      .run(async (track) => {
        try {
          const result = await sendRoleOperation(
            connected,
            "agent.relaunch",
            args,
            track,
            focus.dismiss,
          );
          clear();
          if (!result) return;
          if (launch.mode) {
            launch.mode.resumed(result, false, arrival);
            return;
          }
          verifyTerminalFallback(source, args.session, result.terminal);
          if (!sameModeView(arrival)) return;
          if ("terminal" in result) {
            const { id, generation } = result.terminal;
            showStarted({ id, generation, from: arrival.from });
          }
          revealTerminal();
        } catch (cause) {
          if (
            cause instanceof CoreError &&
            cause.code === "generation_mismatch"
          ) {
            clear();
            return;
          }
          if (roster)
            setRoleRefused({
              op: "agent.relaunch",
              roleId: args.role_id,
              error: cause,
            });
          throw cause;
        }
      }, "shown")
      .then(focus.restore);
  }

  const managedPreparing = () =>
    Boolean(managedLaunch()) && action.running() && !awaitingFullLimit();
  // ADE-1008: a client that is asked who pays can stay silent for a while, and the start then goes on
  // by itself. Said only when it takes long: most start at once. While the person has a question to
  // answer nothing is late, and their answer sends the start anew.
  const [startLate, setStartLate] = createSignal(false);
  createEffect(
    () =>
      action.running() && !awaitingFullLimit()
        ? (attemptedLaunch() ?? managedLaunch())
        : undefined,
    (launch) => {
      setStartLate(false);
      if (!launch) return;
      const timer = setTimeout(() => setStartLate(true), START_LATE_MS);
      return () => clearTimeout(timer);
    },
  );
  /** The same error object: any later operation's end takes its place. */
  const goOnRefusal = (roleId?: string) => {
    const refused = goOnRefused();
    return refused &&
      action.error() === refused.error &&
      (roleId === undefined || refused.roleId === roleId)
      ? refused.error
      : undefined;
  };
  const operationError = () =>
    managedRefusal() || goOnRefusal() ? null : action.error();
  /**
   * ADE-643, ADE-746: the last press in each kind of open window of a role's header, with its role:
   * the replacement form, the move window, and a window that saves a setting at once. The window
   * stands over the page, on a phone over all of it, and shows the refusal itself. A single agent
   * has two headers at once, on «Обзор» and on «Терминалы»: `header` is the one whose window it is.
   */
  const [pressedForms, setPressedForms] = createSignal<
    readonly {
      header: string;
      roleId: string;
      form: "replace" | WindowForm;
    }[]
  >([]);
  const [windowRefused, setWindowRefused] = createSignal<{
    error: unknown;
    form: WindowForm;
  }>();
  /**
   * The refusal of the move or of a setting, and the kind of window that asked, until another
   * operation ends.
   */
  const refusedWindow = () => {
    const refused = windowRefused();
    return refused && action.error() === refused.error ? refused : undefined;
  };
  /** `work`, whose refusal the window of `form` says. */
  const askedIn = <T,>(form: WindowForm, work: Promise<T>) =>
    work.catch((error: unknown) => {
      setWindowRefused({ error, form });
      throw error;
    });
  // Without a connection the same terminal stays chosen, and the form waits.
  createEffect(
    () => terminal()?.id,
    (id, before) => {
      if (id && before) replaceDraft.leaveTab(terminal()?.agent?.role_id);
    },
  );

  const runs = (tab: Common_Terminal) =>
    tab.state === "running" || tab.state === "starting";

  /**
   * ADE-835: a person's start of a stopped agent can come just after adehq's own. Its refusal then
   * says only that the agent runs already, and the running agent is the answer.
   */
  async function ranAlready(
    connected: NonNullable<ReturnType<typeof client>>,
    roleId: string,
    error: unknown,
  ) {
    if (
      !(error instanceof CoreError) ||
      (error.code !== "generation_mismatch" && error.code !== "role_running")
    )
      return false;
    const listed = await connected
      .request("terminal.list", { project_id: projectId() })
      .catch(() => undefined);
    return Boolean(
      listed?.terminals.some(
        (tab) => tab.agent?.role_id === roleId && runs(tab),
      ),
    );
  }

  function setRelaunchActivity(roleId: string) {
    const target = terminals().find((tab) => tab.agent?.role_id === roleId);
    setActivity(target && !runs(target) ? "startingRole" : "changingRole");
  }

  function rememberFullLimitOpener() {
    const opener = document.activeElement;
    let dismissed = false;
    return {
      dismiss: () => {
        dismissed = true;
      },
      restore: () => {
        if (dismissed && opener instanceof HTMLElement)
          onSettled(() => {
            if (mounted && opener.isConnected)
              opener.focus({ preventScroll: true });
          });
      },
    };
  }

  async function sendRoleOperation<
    K extends "agent.start" | "agent.relaunch" | "agent.stop" | "role.remove",
  >(
    connected: CoreClient,
    op: K,
    args: Args<K>,
    track: (opId: string) => void,
    dismissed: () => void,
    keepFullAccountUnpinned = false,
    {
      abandoned,
      checkChargesFor,
    }: { abandoned?: () => boolean; checkChargesFor?: string } = {},
  ): Promise<Result<K> | undefined> {
    const project = projectId();
    const here = consentRoute();
    if (checkChargesFor) {
      await readNamedPressCharges(connected, checkChargesFor);
      if (
        abandoned?.() ||
        !here() ||
        !mounted ||
        client() !== connected ||
        projectId() !== project
      )
        return;
    }
    let sent = args;
    for (;;) {
      const operation = prepareOperation(op, sent);
      track(operation.opId);
      try {
        return await operation.attempt(connected);
      } catch (error) {
        if (
          abandoned?.() ||
          !askFullLimit ||
          (op !== "agent.start" && op !== "agent.relaunch") ||
          !("role" in sent || "session" in sent)
        )
          throw error;
        const refusal = fullLimitRefusal(connected, error);
        if (
          !refusal ||
          (refusal.kind === "full" &&
            (sent.by_plan ||
              (sent.confirm_full_limit?.read_at === refusal.readAt &&
                (!refusal.mayChargeExtra ||
                  sent.confirm_full_limit.confirm_extra_charge)))) ||
          (refusal.kind === "unknown" &&
            sent.confirm_unknown_limit?.offer_id === refusal.offerId) ||
          (sent.expect_account_id &&
            sent.expect_account_id !== refusal.accountId)
        )
          throw error;
        const account = core
          .accounts()
          ?.list()
          .find(({ id }) => id === refusal.accountId);
        const resume =
          "session" in sent
            ? sent.session === "resume"
            : Boolean(sent.resume_past || sent.resume_from_session);
        const cost = refusal.mayChargeExtra
          ? ((refusal.kind === "full"
              ? accountCostHint(account, "full-limit")
              : undefined) ?? strings.core.launchAccount.overageStart)
          : undefined;
        if (!mounted || client() !== connected || projectId() !== project)
          return undefined;
        const abort = new AbortController();
        const question = { abort, client: connected, project };
        setFullLimitQuestion(question);
        const payer = resume
          ? conversationPayerWarning(refusal.paidElsewhere, account, {
              client: refusal.client ?? sent.client,
              resume,
            })
          : undefined;
        const offer =
          refusal.kind === "full"
            ? { ...refusal, accountName: account?.label, resume, payer, cost }
            : { ...refusal, resume, payer, cost };
        const accepted = await askFullLimit(offer, abort.signal, here).finally(
          () => {
            if (fullLimitQuestion() === question)
              setFullLimitQuestion(undefined);
          },
        );
        if (
          !accepted ||
          abandoned?.() ||
          !here() ||
          !mounted ||
          client() !== connected ||
          projectId() !== project
        ) {
          if (accepted === false && here()) dismissed();
          return undefined;
        }
        const accountClient = refusal.client ?? account?.client ?? sent.client;
        sent = {
          ...sent,
          ...(!resume &&
          accountClient &&
          (refusal.kind !== "full" ||
            !keepFullAccountUnpinned ||
            (error instanceof CoreError && error.code === "no_account"))
            ? { account_id: refusal.accountId, client: accountClient }
            : {}),
          expect_account_id: refusal.accountId,
          ...(refusal.kind === "unknown"
            ? {
                by_plan: false,
                confirm_full_limit: undefined,
                confirm_unknown_limit: {
                  offer_id: refusal.offerId,
                  ...(cost ? { confirm_extra_charge: true } : {}),
                },
              }
            : {
                confirm_unknown_limit: undefined,
                confirm_full_limit: {
                  read_at: refusal.readAt,
                  ...(cost ? { confirm_extra_charge: true } : {}),
                },
              }),
        };
      }
    }
  }

  function mutateRole<
    K extends "agent.start" | "agent.relaunch" | "agent.stop" | "role.remove",
  >(
    op: K,
    args: Args<K>,
    onSuccess?: (result: Result<K>) => void,
    onFailure?: () => void,
    /** A relaunch pressed in «Заменить агента». */
    replaces = false,
    /** The role that this start takes the place of. */
    instead?: GivesPlace,
    roster?: true,
    resolution?: ShownResolution,
    keepFullAccountUnpinned = false,
    {
      mode,
      checkChargesFor,
    }: { mode?: ModeRelaunch; checkChargesFor?: string } = {},
  ) {
    const connected = client();
    if (!connected || busy()) return;
    const focus = rememberFullLimitOpener();
    setAttemptedAgent(undefined);
    const startAttempt: LaunchAttempt | undefined =
      op === "agent.start" && "role" in args
        ? { op, args, onSuccess }
        : undefined;
    if (startAttempt) setAttemptedLaunch(startAttempt);
    else if (op === "agent.relaunch" && "session" in args && !mode)
      setAttemptedLaunch({ op, args, replaces, roster });
    else setAttemptedLaunch(undefined);
    const attempted = attemptedLaunch();
    let launch: ManagedLaunch | undefined;
    if (op === "agent.start" && "role" in args && args.managed) {
      launch = { op, args, onSuccess };
    } else if (
      op === "agent.relaunch" &&
      "session" in args &&
      (args.managed ??
        terminals().some(
          (tab) =>
            tab.agent?.role_id === args.role_id &&
            tab.agent?.notes.includes("managed_dialogue"),
        ))
    ) {
      launch = { op, args, mode };
    }
    setManagedLaunch(launch);
    // The signal still holds the previous launch until the next flush.
    const modeLaunch = mode && launch;
    // Choosing the terminal during a download leaves its earlier launch behind.
    const abandonedModeLaunch = () =>
      Boolean(modeLaunch && managedLaunch() !== modeLaunch);
    if (op === "agent.relaunch" && "role_id" in args)
      setRelaunchActivity(args.role_id);
    else setActivity("changingRole");
    const from = startPlace();
    const viewAtPress = roleViewRevision;
    let idleRefused = false;
    let startedTerminal: StartedTerminal | undefined;
    // The role whose agent stood at the press. A replacement asks for another agent than the one
    // that runs, so its refusal is always said.
    const stood =
      op === "agent.relaunch" &&
      "session" in args &&
      !replaces &&
      terminals().some(
        (tab) => tab.agent?.role_id === args.role_id && !runs(tab),
      )
        ? args.role_id
        : undefined;
    // A form that waits for the answer stays open, and so does its line.
    void action
      .run(
        async (track) => {
          const result = await startInPlace(connected, track, instead, () =>
            sendRoleOperation(
              connected,
              op,
              args,
              track,
              focus.dismiss,
              keepFullAccountUnpinned,
              { abandoned: abandonedModeLaunch, checkChargesFor },
            ),
          ).catch(async (error: unknown) => {
            if (abandonedModeLaunch()) return;
            if (
              mode &&
              "wait_ms" in args &&
              args.wait_ms &&
              error instanceof CoreError &&
              error.code === "not_idle"
            ) {
              idleRefused = true;
              return;
            }
            if (!mode && stood && (await ranAlready(connected, stood, error)))
              return;
            refreshLaunchResolution(error, resolution);
            if ("go_on" in args && args.go_on && "role_id" in args)
              setGoOnRefused({ roleId: args.role_id, error });
            if (op === "agent.start" && "role" in args)
              setStartRefused({ key: args.role.key, error });
            if (
              (op === "agent.relaunch" || op === "role.remove") &&
              "role_id" in args
            )
              setRoleRefused({ op, roleId: args.role_id, error });
            throw error;
          });
          if (roster && attemptedLaunch() === attempted) clearRosterAttempt();
          if (!result || abandonedModeLaunch()) return;
          if ("terminal" in result && !mode) {
            const { id, generation } = result.terminal;
            if (startAttempt) startedTerminal = { id, generation };
            if (op === "agent.start" || op === "agent.relaunch") {
              if (roleViewRevision === viewAtPress)
                showStarted({ id, generation, from });
            } else setChosen(id);
          }
          onSuccess?.(result);
        },
        onSuccess || replaces ? undefined : "shown",
      )
      .then((ok) => {
        if (startAttempt)
          startAttempt.startedTerminal = ok ? (startedTerminal ?? null) : null;
        if (!abandonedModeLaunch()) {
          focus.restore();
          if (!ok) onFailure?.();
        }
        mode?.settled(idleRefused);
      });
  }

  function relaunch(
    args: Args<"agent.relaunch">,
    roster?: true,
    onSuccess?: (result: Result<"agent.relaunch">) => void,
    resolution?: ShownResolution,
    checkChargesFor?: string,
  ) {
    mutateRole(
      "agent.relaunch",
      args,
      onSuccess,
      undefined,
      false,
      undefined,
      roster,
      resolution,
      false,
      { checkChargesFor },
    );
  }

  function relaunchMode(
    args: Args<"agent.relaunch">,
    mode: ModeRelaunch,
    arrival?: ModeArrival,
  ) {
    mutateRole(
      "agent.relaunch",
      args,
      (result) => mode.resumed(result, args.managed === true, arrival),
      undefined,
      false,
      undefined,
      undefined,
      undefined,
      false,
      {
        mode,
        checkChargesFor: args.expect_account_id
          ? namedPressChargeAccount(
              core
                .accounts()
                ?.list()
                .find((account) => account.id === args.expect_account_id),
            )?.id
          : undefined,
      },
    );
  }

  function create(
    input: Args<"terminal.create">,
    agent?: AgentProgram,
    onCreated?: (id: string) => void,
  ) {
    if (busy()) return;
    clearRosterAttempt();
    setManagedLaunch(undefined);
    setAttemptedAgent(agent);
    setActivity(agent ? "launching" : "creating");
    const from = startPlace();
    return action.run(async (track) => {
      const created = await core.createTerminal(input, track);
      const { id, generation } = created;
      if (agent) showStarted({ id, generation, from });
      else setChosen(id);
      onCreated?.(created.id);
    }, "shown");
  }

  // The account moves of the project's roles, the newest of each (accounts.md 5).
  const [moves, setMoves] = createSignal<Moves>({});
  const moved = (roleId: string) => moves()[roleId];
  const setMoved = (move: Common_AccountMove) =>
    setMoves((held) => withMove(held, move));

  // S3-H5: the newest handover of each role (handover.md 4.4), from the
  // roles the core publishes when the connection carries them, else from
  // `role.list`, and from the answers of the handover's own operations.
  const liveRoles = () => core.liveRoles?.(projectId()) ?? null;
  const [heldHandovers, setHeldHandovers] = createSignal<
    ReadonlyMap<string, Common_AdapterHandover>
  >(new Map());
  const rememberHandover = (
    roleId: string,
    handover: Common_AdapterHandover | undefined,
  ) => {
    if (!handover) return;
    setHeldHandovers((held) => {
      const known = held.get(roleId);
      // A read each second mostly repeats the record: keep the one held then.
      if (known && JSON.stringify(known) === JSON.stringify(handover))
        return held;
      if (known && newerHandover(known, handover) === known) return held;
      return new Map(held).set(roleId, handover);
    });
  };
  // The live roles last: within one step they are the later word.
  const handover = (roleId: string) =>
    newerHandover(
      heldHandovers().get(roleId),
      liveRoles()?.find((role) => role.id === roleId)?.handover,
    );
  const newRoleProfile = (client: Common_AccountClient) =>
    newRoleValues(client, core.newRolesPermission());
  // Without the roles topic, `role.list` is read when a role tab changes and
  // each second while a handover is unfinished.
  const [handoverTick, setHandoverTick] = createSignal(0);
  // What that read said of the roles: where role control is not offered, the
  // saved answer language is known from here alone.
  const [listedRoles, setListedRoles] = createSignal<
    readonly Common_AdapterRole[]
  >([]);
  // The list is of this connection. The one before it stays on screen until then.
  const [rolesListed, setRolesListed] = createSignal(false);
  const [rolesFailed, setRolesFailed] = createSignal(false);
  const [rolesRetry, setRolesRetry] = createSignal(0);
  createEffect(
    () => {
      if (liveRoles() !== null) return null;
      const connected = client();
      if (!connected || !roleAvailable()) return null;
      const tabs = terminals()
        .filter((item) => item.agent)
        .map((item) => `${item.id}:${item.generation}:${item.state}`)
        .join(",");
      return `${connected.welcome.core.instance_id}|${projectId()}|${tabs}|${handoverTick()}|${rolesRetry()}`;
    },
    (source) => {
      const connected = client();
      setRolesFailed(false);
      if (source === null || !connected) {
        setRolesListed(false);
        return;
      }
      let live = true;
      connected
        .request("role.list", { project_id: projectId() })
        .then(({ roles }) => {
          if (!live) return;
          setListedRoles(roles);
          setRolesListed(true);
          for (const role of roles) rememberHandover(role.id, role.handover);
        })
        .catch(() => {
          if (live) setRolesFailed(true);
        });
      return () => {
        live = false;
      };
    },
  );
  // A handover's operations run outside the project's action: a wait for the
  // agent's pause or its note takes minutes, and «Остановить» stays available
  // meanwhile (handover.md 3.1).
  const [handoverWork, setHandoverWork] = createSignal<
    ReadonlyMap<string, HandoverWork>
  >(new Map());
  const setWork = (roleId: string, work: HandoverWork | undefined) =>
    setHandoverWork((held) => {
      const next = new Map(held);
      if (work) next.set(roleId, work);
      else next.delete(roleId);
      return next;
    });
  const workRunning = () =>
    [...handoverWork().values()].some((work) => work.running);
  createEffect(
    () =>
      liveRoles() === null &&
      ([...heldHandovers().values()].some(unfinished) || workRunning()),
    (polling) => {
      if (!polling) return;
      const timer = setInterval(
        () => setHandoverTick((count) => count + 1),
        1000,
      );
      return () => clearInterval(timer);
    },
  );
  function runHandover<K extends "agent.relaunch" | "agent.handover_confirm">(
    roleId: string,
    op: K,
    args: Args<K>,
    handlers: {
      onDone?: (result: Result<K>) => void;
      /** Takes the failure; without it the header shows the error. */
      onFailure?: (error: unknown) => void;
      resolution?: ShownResolution;
    } = {},
  ) {
    const connected = client();
    if (!connected || handoverWork().get(roleId)?.running) return;
    clearRosterAttempt(roleId);
    setWork(roleId, { running: true });
    const operation = prepareOperation(op, args);
    void operation.attempt(connected).then(
      (result) => {
        rememberHandover(roleId, result.handover);
        if ("move" in result && result.move) setMoved(result.move);
        setWork(roleId, undefined);
        setHandoverTick((count) => count + 1);
        handlers.onDone?.(result);
      },
      (error: unknown) => {
        refreshLaunchResolution(error, handlers.resolution);
        setWork(
          roleId,
          handlers.onFailure
            ? undefined
            : {
                running: false,
                error,
                ...(op === "agent.relaunch" && "session" in args
                  ? { attempted: { op, args, replaces: true } }
                  : {}),
              },
        );
        setHandoverTick((count) => count + 1);
        handlers.onFailure?.(error);
      },
    );
  }

  function moveAccount(
    args: Args<"account.move">,
    onSuccess?: () => void,
    onFailure?: (error: unknown) => void,
  ) {
    const connected = client();
    if (!connected || busy()) return;
    clearRosterAttempt();
    setAttemptedAgent(undefined);
    setManagedLaunch(undefined);
    setActivity("changingRole");
    let refusal: unknown;
    void action
      .run(async (track) => {
        const operation = prepareOperation("account.move", args);
        track(operation.opId);
        const result = await operation
          .attempt(connected)
          .catch((error: unknown) => {
            refusal = error;
            setWindowRefused({ error, form: "move" });
            throw error;
          });
        setMoved(result.move);
        onSuccess?.();
      })
      .then((ok) => {
        if (!ok) onFailure?.(refusal);
      });
  }

  function closeTerminal(current: Common_Terminal) {
    if (busy()) return;
    clearRosterAttempt();
    setAttemptedAgent(undefined);
    setManagedLaunch(undefined);
    setActivity("closing");
    void action.run((track) => core.closeTerminal(current, track), "shown");
  }

  function close() {
    const current = terminal();
    if (current) closeTerminal(current);
  }

  function respawn(current: Common_Terminal) {
    if (busy()) return;
    clearRosterAttempt();
    setManagedLaunch(undefined);
    setAttemptedAgent(terminalAgent(current));
    setActivity("launching");
    const from = startPlace();
    void action.run(async (track) => {
      await core.respawnTerminal(current, track);
      // The tab is the one it was; a person who left it is not brought back.
      setStartedAgent(
        movedOn(from)
          ? undefined
          : { id: current.id, generation: current.generation + 1, from },
      );
    }, "shown");
  }

  const accounts = () => core.accounts();

  return {
    projectId,
    /** The core's accounts, when it negotiated them (accounts.md 6.1). */
    accounts,
    action,
    checkingCharges,
    trackChargeCheck: (active: () => boolean) => setChargeCheck(() => active),
    operationError,
    pressedForms,
    setPressedForms,
    replaceDraft,
    refusedWindow,
    /**
     * The same for the page, which shows no refusal that an open window shows: the move window and
     * a setting's window show their own alone, and the replacement form any other.
     */
    pageError() {
      const form = refusedWindow()?.form ?? "replace";
      return pressedForms().some((pressed) => pressed.form === form)
        ? null
        : operationError();
    },
    /** Why the role's restart after its limit was refused: its header says so. */
    goOnRefusal: (roleId: string) => goOnRefusal(roleId),
    /** Why the last start of the role was refused, until another operation ends. */
    startRefusal(key: string) {
      const refused = startRefused();
      return refused?.key === key && action.error() === refused.error
        ? refused.error
        : undefined;
    },
    /** Why the role's last restart or removal was refused, until another operation ends. */
    roleRefusal(op: "agent.relaunch" | "role.remove", roleId: string) {
      const refused = roleRefused();
      return refused?.op === op &&
        refused.roleId === roleId &&
        action.error() === refused.error
        ? refused.error
        : undefined;
    },
    activity,
    /** What the page adds once a start takes long. */
    startLate: () =>
      startLate() && action.running() ? strings.terminal.startLate : undefined,
    awaitingFullLimit,
    attemptedAgent,
    attemptedLaunch,
    currentLaunchAttempt: () => currentLaunchAttempt,
    launchResolutionRetry,
    refreshLaunchResolution,
    relaunch,
    relaunchMode(
      args: Args<"agent.relaunch">,
      resumed: ModeRelaunch["resumed"],
      settled: ModeRelaunch["settled"],
    ) {
      relaunchMode(args, { resumed, settled });
    },
    /** Shows a refusal the page already knows of, without asking the core. */
    refuseLaunch(
      roleId: string,
      attempted: Extract<AttemptedLaunch, { op: "agent.relaunch" }>,
      error: unknown,
    ) {
      if (busy()) return;
      if (attempted.args.handover) {
        clearRosterAttempt(roleId);
        setWork(roleId, { running: false, error, attempted });
        return;
      }
      setAttemptedAgent(undefined);
      setManagedLaunch(undefined);
      setAttemptedLaunch(attempted);
      setRoleRefused({ op: "agent.relaunch", roleId, error });
      void action.run(() => Promise.reject(error));
    },
    /** The role whose account its person wants to choose; its header opens the list. */
    accountAsked,
    askAccount(roleId: string | undefined) {
      if (roleId) {
        action.clear();
        setWork(roleId, undefined);
      }
      setAccountAsked(roleId);
    },
    /** The terminal opened from a roster launch warning; its compact header opens details. */
    detailsAsked,
    askDetails(terminalId: string | undefined) {
      setDetailsAsked(terminalId);
    },
    busy,
    awaitsCore,
    elsewhere,
    connected,
    client,
    terminal,
    terminals,
    roleAvailable,
    /** The project's roles, once the live topic or this connection's list is ready. */
    projectRoles: () =>
      liveRoles() ?? (rolesListed() ? listedRoles() : undefined),
    rolesFailed,
    rolesRetry,
    retryRoles: () => setRolesRetry((count) => count + 1),
    /** Whether `ade` works in the project's tabs: without it no role is introduced. */
    roleControl: core.roleControl,
    roleTab,
    mutateRole,
    managedLaunchFor,
    managedPreparing,
    moveAccount,
    moved,
    setMoved,
    /** The role's newest handover, when it had one (handover.md 4.4). */
    handover,
    runHandover,
    /** One of the role's handover operations is waiting for the core. */
    handoverRunning: (roleId: string) =>
      Boolean(handoverWork().get(roleId)?.running),
    /** The last handover operation of the role that the core refused. */
    handoverError: (roleId: string) => handoverWork().get(roleId)?.error,
    /** The replacement that error refused. */
    handoverAttempt: (roleId: string) => handoverWork().get(roleId)?.attempted,
    clearHandoverError: (roleId: string) => setWork(roleId, undefined),
    restoredRoles: core.restoredRoles,
    worktreeSandbox: () => core.worktreeSandbox?.(),
    savedSandbox: (key: string) =>
      liveRoles()?.find((role) => role.key === key || role.id === key)
        ?.sandbox ?? "off",
    /** What the person chose for the role; its session can run another model. */
    savedModel(key: string) {
      const role = (liveRoles() ?? listedRoles()).find(
        (each) => each.key === key || each.id === key,
      );
      return {
        client: role?.client,
        model: role?.model ?? null,
        effort: role?.effort ?? null,
        local: role?.local,
      };
    },
    setSandbox(roleId: string, sandbox: Args<"role.set_sandbox">["sandbox"]) {
      const connected = client();
      if (!connected || busy()) return;
      clearRosterAttempt();
      setActivity("changingRole");
      void action.run(
        () =>
          askedIn(
            "setting",
            connected.request("role.set_sandbox", {
              role_id: roleId,
              sandbox,
            }),
          ),
        "shown",
      );
    },
    /** The owner turned off that adehq answers the clients' trust questions. */
    folderTrustOff: () => core.skipFolderTrust() === false,
    /** The app-wide permission of new roles; undefined on an older core. */
    newRolesPermission: () => core.newRolesPermission(),
    newRoleProfile,
    /**
     * Both saved values of the role, as a form that starts it opens. A start on
     * `client` that creates the role opens on what the core will give it.
     */
    savedProfile(
      key: string,
      client?: Common_AccountClient,
    ): RoleProfileValues {
      const role = (liveRoles() ?? listedRoles()).find(
        (role) => role.key === key || role.id === key,
      );
      if (!role && client) return newRoleProfile(client);
      return {
        language: role?.profile?.answer_language ?? null,
        permission: role?.profile?.permission ?? "default",
      };
    },
    /** ADE-620: the client that a person chose for the role, in a project with a plan. */
    savedClient: (key: string) =>
      chosenClient(liveRoles() ?? listedRoles(), key),
    /**
     * The same for a form that holds a pick of its own: `null` while nobody chose, and `undefined`
     * while the roles are not read on this connection.
     */
    savedChoice(key: string): Common_AccountClient | null | undefined {
      const roles = liveRoles() ?? (rolesListed() ? listedRoles() : undefined);
      return roles && (chosenClient(roles, key) ?? null);
    },
    setProfile(
      roleId: string,
      patch: Omit<Args<"role.set_profile">, "role_id">,
    ) {
      const connected = client();
      if (!connected || busy()) return;
      clearRosterAttempt();
      setActivity("changingRole");
      void action.run(async () => {
        const { role } = await askedIn(
          "setting",
          connected.request("role.set_profile", {
            role_id: roleId,
            ...patch,
          }),
        );
        setListedRoles((listed) =>
          listed.map((each) => (each.id === role.id ? role : each)),
        );
      }, "shown");
    },
    worktrees,
    worktreeId,
    setWorktree,
    /** The terminal a person or an address chose, not the first one shown. */
    chosen: () => terminals().find((item) => item.id === chosen()),
    // Review B42: a terminal chosen after the owner's key or pointer is
    // their own move, which a palette action's late reply leaves alone.
    setChosen: (id: string) => {
      const changed = id !== terminal()?.id;
      setChosen(id);
      if (changed) noteMove();
    },
    startedAgent,
    clearStartedAgent: () => setStartedAgent(undefined),
    explicitRoleView,
    setRoleView,
    leaveLetters,
    revealTerminal,
    modeArrival,
    sameModeView,
    watchModeVerification,
    checkingMode,
    roleViewRevision: () => roleViewRevision,
    /** Where the core last said a role tab's session file stands (adapters.md 13.4). */
    dialogueUpdate: (terminalId: string) =>
      core.dialogueUpdates().get(terminalId),
    /** Counts the times the core's events were taken up again after a gap. */
    dialogueResync: core.dialogueResync,
    dialogueSnapshots: core.dialogueSnapshots,
    close,
    closeTerminal,
    respawn,
    createShell: (onCreated: (id: string) => void) =>
      create(
        { cwd: { kind: "project", project_id: projectId() } },
        undefined,
        onCreated,
      ),
    // A fresh CLI is separate. The core binds a single-agent resume to the project role.
    launch: (
      program: AgentProgram,
      resume?: Args<"terminal.create">["resume_past"],
      target?: string,
    ) =>
      create(
        resume
          ? {
              cwd: { kind: "project", project_id: projectId() },
              resume_past: resume,
              ...(target ? { target_account_id: target } : {}),
            }
          : agentLaunchRequest(program, projectId(), worktreeId() || null),
        program,
      ),
  };
}

export type ProjectTerminalActions = ReturnType<typeof createProjectTerminals>;

export function ProjectTerminals(props: {
  controls: ProjectTerminalActions;
  open: boolean;
  sandbox?: true;
  single?: boolean;
  agentEntry?: () => JSX.Element;
  roleEntry?: () => JSX.Element;
  standaloneAction?: (
    terminal: () => Common_Terminal,
    client: () => Common_AccountClient,
  ) => JSX.Element;
  /** The tab whose «Запустить» starts the project's agent, for the empty line. */
  agentTab: string;
  /** The task a role holds, from the task journal; none without it. */
  taskOf?: (roleId: string) => RoleTask | null | undefined;
  /** Where a role works, for its «⋯». */
  places?: RolePlaces;
  letterNameOf?: (id: string) => string | undefined;
  letterTaskKey?: (id: string) => string | undefined;
  openLetterTask?: (key: string) => void;
}) {
  const core = useCore();
  const heading = createUniqueId();
  const panelId = createUniqueId();
  const checkout = createUniqueId();
  const tabId = (terminalId: string) => `${panelId}-${terminalId}`;
  // The project keeps the user's choices while the terminal stream is closed.
  const detachedTerminals = new Map<string, number>();
  const [choosing, setChoosing] = createSignal<AgentProgram>();
  const [terminalToFocus, setTerminalToFocus] = createSignal<{
    id: string;
    from?: StartPlace;
    viewRevision?: number;
  }>();
  createEffect(
    () => props.open,
    (open) => {
      if (!open) {
        setTerminalToFocus(undefined);
        setChoosing(undefined);
      }
    },
  );
  const { action, busy, terminal, terminals, client } = props.controls;
  const waiting = useWaiting();
  const [codexCancelled, setCodexCancelled] = createSignal<string>();
  const codexSetup = () => {
    const tab = terminal();
    if (!waiting || !props.open || !tab) return [];
    return waiting
      .codexStarts()
      .rows.filter((start) => start.setup_terminal_id === tab.id);
  };
  /** Why nothing can be pressed: an operation under way, or no connection. */
  const busyReason = () =>
    client() && !props.controls.elsewhere()
      ? text.role.busy
      : text.role.disconnected;
  const accountPlan = useRoleAccountPlan({
    actions: props.controls.accounts,
    // The plan gives accounts, so it says nothing of a role on a person's own server.
    terminal: () => {
      const tab = props.open && !props.sandbox ? terminal() : undefined;
      const role = tab?.agent?.role_id;
      return role && props.controls.savedModel(role).local ? undefined : tab;
    },
    refusal: () => props.controls.operationError(),
  });
  // What a new tab gets per client; a client whose program is missing cannot
  // be started by its button (accounts.md 3.3).
  const starts = createStarts(
    props.controls.accounts,
    props.controls.projectId,
    agentClients,
    () => props.open,
  );
  const lineIds = new Map<Common_AccountClient, string>(
    agentClients.map((client) => [client, createUniqueId()]),
  );
  const lineId = (client: Common_AccountClient) => lineIds.get(client) ?? "";
  // A missing program prevents both starts. Account refusals are checked
  // separately for the selected session or copy target.
  const launchBlocked = (program: AgentProgram) =>
    starts.notInstalled(agents[program].client);
  /** Review B2: the account a launch uses, or why it goes without one. */
  const launchHint = (program: AgentProgram) => {
    const client = agents[program].client;
    const start = starts
      .starts()
      ?.find((entry) => entry.client === client)?.start;
    return start ? startHint(client, start) : undefined;
  };
  const launchError = () => {
    const program = props.controls.attemptedAgent();
    return program ? agentLaunchError(program, action.error()) : null;
  };
  const operationError = (place?: AnswerView["place"]) => (
    <Show when={props.controls.pageError()}>
      {(error) => (
        <Show
          when={launchError()}
          fallback={
            <StartError
              controls={props.controls}
              error={error()}
              texts={moveErrorText}
              place={place}
            />
          }
        >
          {(message) => (
            <div
              class="core-error press-answer"
              role="alert"
              ref={(element) => place?.(element)}
            >
              <p>{message().text}</p>
              <a
                href={message().install}
                target="_blank"
                rel="noopener noreferrer"
              >
                {text.installAgent}
              </a>
            </div>
          )}
        </Show>
      )}
    </Show>
  );
  const respawnReason = createUniqueId();
  const endedAgent = () => {
    const current = terminal();
    return current &&
      (current.state === "exited" || current.state === "lost") &&
      !current.agent &&
      terminalAgent(current)
      ? current
      : null;
  };
  const [attachmentInput, setAttachmentInput] =
    createSignal<AttachmentInsert>();
  let pastePictures: AttachmentPaste | undefined;
  const view = createMemo(
    () => {
      const current = terminal();
      return current
        ? {
            id: current.id,
            generation: current.generation,
            agent: terminalAgent(current),
          }
        : null;
    },
    {
      equals: (previous, next) =>
        previous?.id === next?.id &&
        previous?.generation === next?.generation &&
        previous?.agent === next?.agent,
    },
  );

  /** The agent just started here, once its own view shows and no form does. */
  const agentToFocus = () => {
    const started = props.controls.startedAgent();
    const shown = view();
    return started &&
      !choosing() &&
      shown?.id === started.id &&
      shown.generation === started.generation
      ? started
      : undefined;
  };
  /** Not on a touch screen, where the focus opens the keyboard. */
  const startMayFocus = ({ from }: StartedAgent) =>
    !window.matchMedia(`(pointer: coarse), ${PHONE_QUERY}`).matches &&
    !movedOn(from);

  // ADE-73: the agent starts on «Обзор» or «Агенты»; here a terminal, plain
  // or running a client's CLI with the account the line under it names.
  const launchName = (program: AgentProgram) =>
    props.single
      ? text.single.separateAgent(
          strings.accounts.clients[agents[program].client],
        )
      : strings.shell.palette.actions[agents[program].command];
  const markOf = (item: Common_Terminal) =>
    item.agent?.client ?? terminalClient(item);
  let tablist: HTMLDivElement | undefined;
  /** The arrows, Home and End move between the tabs, as in a tab list. */
  const moveTab = (event: KeyboardEvent) => {
    const list = terminals();
    const index = list.findIndex((item) => item.id === terminal()?.id);
    const next =
      event.key === "ArrowRight"
        ? (index + 1) % list.length
        : event.key === "ArrowLeft"
          ? (index - 1 + list.length) % list.length
          : event.key === "Home"
            ? 0
            : event.key === "End"
              ? list.length - 1
              : -1;
    const target = list[next];
    if (!target) return;
    event.preventDefault();
    props.controls.setChosen(target.id);
    onSettled(() =>
      tablist
        ?.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')
        ?.focus(),
    );
  };

  // ADE-83: a role tab holds the terminal and the dialogue.
  const wide = createWide();
  const compactView = createMedia(COMPACT_TERMINALS);
  const phoneView = createMedia(PHONE_QUERY);
  const compact = () => !props.sandbox && compactView();
  const [toolbarHost, setToolbarHost] = createSignal<HTMLDivElement>();
  const [attachHost, setAttachHost] = createSignal<HTMLDivElement>();
  const updateTabsFade = () => {
    if (!tablist) return;
    if (!compact() || !phoneView()) {
      tablist.toggleAttribute("data-more-start", false);
      tablist.toggleAttribute("data-more-end", false);
      return;
    }
    const start = tablist.scrollLeft;
    const moreStart = start > 0.5;
    const moreEnd = tablist.scrollWidth - tablist.clientWidth - start > 0.5;
    tablist.toggleAttribute("data-more-start", moreStart);
    tablist.toggleAttribute("data-more-end", moreEnd);
  };
  const tablistObserver = new ResizeObserver(updateTabsFade);
  document.fonts.addEventListener("loadingdone", updateTabsFade);
  onCleanup(() => {
    tablistObserver.disconnect();
    document.fonts.removeEventListener("loadingdone", updateTabsFade);
  });
  const revealInStrip = () => {
    const tab = tablist?.querySelector('[aria-selected="true"]');
    if (!tablist || !tab) return;
    const strip = tablist.getBoundingClientRect();
    const item = tab.getBoundingClientRect();
    const { scrollPaddingLeft, scrollPaddingRight } = getComputedStyle(tablist);
    const left = item.left - strip.left - (parseFloat(scrollPaddingLeft) || 0);
    const right =
      item.right - strip.right + (parseFloat(scrollPaddingRight) || 0);
    if (left < 0) tablist.scrollLeft += left;
    else if (right > 0) tablist.scrollLeft += right;
    updateTabsFade();
    return tab;
  };
  createEffect(
    () => {
      if (!props.open) return undefined;
      return [
        compact(),
        phoneView(),
        terminal()?.id,
        ...terminals().map((item) => terminalName(item)),
      ];
    },
    (state) => {
      if (!state) return;
      onSettled(updateTabsFade);
    },
  );
  // A selection from the address or palette can land on another row or
  // beyond the edge of the short window's single horizontal strip.
  createChangeEffect(
    () => (props.open ? terminal()?.id : undefined),
    (id) => {
      if (!id) return;
      onSettled(() => {
        const tab = revealInStrip();
        if (!compact())
          revealQuietly(tab, { block: "nearest", inline: "nearest" });
      });
    },
  );
  // When the rows fold into a strip, leave the reader's page position alone.
  createChangeEffect(
    () => props.open && compact(),
    (entered) => {
      if (!entered) return;
      onSettled(() => {
        revealInStrip();
      });
    },
  );
  const isRole = () => Boolean(terminal()?.agent);
  const agentRuns = () => {
    const current = terminal();
    return current !== undefined && runningAgent(current) !== undefined;
  };
  const detected = () => {
    const current = terminal();
    return current && !current.agent ? terminalClient(current) : undefined;
  };
  // The core's foreground observation lets Dialogue open before a file exists.
  const handStartedDialogue = () => {
    const current = terminal();
    const mark = current?.hand_session?.client;
    return (
      current !== undefined &&
      !props.sandbox &&
      !current.agent &&
      !terminalAgent(current) &&
      (mark === "claude_code" || mark === "codex") &&
      (client()?.welcome.features.includes("agents") ?? false)
    );
  };
  const detectedKey = () => {
    const current = terminal();
    const mark = detected();
    return current && mark && `${current.id}:${current.generation}:${mark}`;
  };
  const handRecordPath = createMemo(
    () => terminal()?.hand_session?.transcript_path,
  );
  const [transcriptAvailableFor, setTranscriptAvailableFor] =
    createSignal<string>();
  const [detectedDialogueFor, setDetectedDialogueFor] = createSignal<string>();
  const detectedTranscriptAvailable = () =>
    Boolean(detectedKey() && transcriptAvailableFor() === detectedKey());
  const detectedDialogueAvailable = () =>
    handStartedDialogue() || detectedTranscriptAvailable();
  const setView = (view: RoleView) => {
    if (isRole()) props.controls.setRoleView(view);
    else
      setDetectedDialogueFor(view === "dialogue" ? detectedKey() : undefined);
  };
  const managed = () =>
    terminal()?.agent?.notes.includes("managed_dialogue") === true;
  const sessionEnded = () =>
    terminal()?.state === "exited" || terminal()?.state === "lost";
  const stoppedRole = () => isRole() && sessionEnded();
  const stoppedKey = () => {
    const current = terminal();
    return current && stoppedRole()
      ? `${current.id}:${current.generation}`
      : undefined;
  };
  const roleId = () => terminal()?.agent?.role_id;
  const hasLetters = () => !props.single && !props.sandbox && Boolean(roleId());
  const hasTerminalView = () => !managed() || (props.single && stoppedRole());
  const hasRoleViewSwitch = createMemo(
    () => !props.sandbox && (hasTerminalView() || hasLetters()),
  );
  const stoppedSoloTerminal = () =>
    props.single &&
    stoppedRole() &&
    props.controls.explicitRoleView() === "terminal";
  const selectedView = (): RoleView => {
    if (!isRole())
      return detectedDialogueAvailable() &&
        detectedDialogueFor() === detectedKey()
        ? "dialogue"
        : "terminal";
    const explicit = props.controls.explicitRoleView();
    if (explicit === "letters" && hasLetters()) return explicit;
    if (managed() && !stoppedSoloTerminal()) return "dialogue";
    if (explicit && explicit !== "letters") return explicit;
    return !props.sandbox && wide() ? "dialogue" : "terminal";
  };
  const lettersShown = () => selectedView() === "letters";
  const splitView = () =>
    wide() &&
    !props.sandbox &&
    (isRole()
      ? !managed() && selectedView() === "dialogue"
      : detectedDialogueAvailable());
  const standaloneViews = createMemo(
    () =>
      !isRole() &&
      detectedDialogueAvailable() &&
      !props.sandbox &&
      !compact() &&
      Boolean(client()),
  );
  const terminalShown = () =>
    !lettersShown() &&
    (!managed() || stoppedSoloTerminal()) &&
    (props.sandbox || splitView() || selectedView() === "terminal");
  const dialogueShown = () => splitView() || selectedView() === "dialogue";
  const standaloneBackToTerminal = () =>
    compact() && !wide() ? dialogueShown() : undefined;
  // ADE-506: a started agent asks for the focus only while its terminal is on
  // its way here. With «Терминалы» left, another tab chosen or the dialogue in
  // its place, the request is dropped, so a later visit finds none.
  createEffect(
    () => {
      const started = props.controls.startedAgent();
      if (!started || !props.open) return started;
      const listed = terminals().find((item) => item.id === started.id);
      // The core's word of the new run may come after its reply.
      if (!listed || listed.generation < started.generation) return undefined;
      return listed.generation === started.generation &&
        terminal()?.id === started.id &&
        terminalShown()
        ? undefined
        : started;
    },
    (missed) => {
      if (missed) props.controls.clearStartedAgent();
    },
  );
  let lettersViews: HTMLDivElement | undefined;
  let lettersHeading: HTMLHeadingElement | undefined;
  let dialogueRegion: HTMLDivElement | undefined;
  let screenRegion: HTMLDivElement | undefined;
  /**
   * control.md 6.4: «Открыть вкладку», the tab's own screen in view; from the
   * palette's other tab, without a scroll (arrival.ts).
   */
  const showScreen = () => {
    const current = terminal();
    // Switching from Dialogue mounts a fresh terminal after its fonts load.
    // Let the emulator take the request when its input is ready.
    const allowFocus =
      !isRole() ||
      !window.matchMedia(`(pointer: coarse), ${PHONE_QUERY}`).matches;
    const returning =
      allowFocus && !terminalShown() && current && !stoppedRole() && client();
    if (returning) setTerminalToFocus({ id: current.id, from: startPlace() });
    setView("terminal");
    onSettled(() => {
      revealQuietly(screenRegion, { block: "nearest" });
      if (allowFocus && !returning)
        focusQuietly(screenRegion?.querySelector<HTMLElement>("textarea"));
    });
  };
  /** «Диалог» in the role tab's header: the dialogue in view, and the keyboard in it. */
  const showDialogue = () => {
    if (terminalToFocus()?.from) setTerminalToFocus(undefined);
    setView("dialogue");
    const revision = props.controls.roleViewRevision();
    onSettled(() => {
      if (props.open && props.controls.roleViewRevision() === revision)
        focusQuietly(
          dialogueRegion?.querySelector<HTMLElement>('[role="log"]'),
          window.matchMedia(PHONE_QUERY).matches
            ? { preventScroll: true }
            : undefined,
        );
    });
  };
  const [managedActivity, setManagedActivity] = createSignal<ManagedActivity>();
  const [modeSwitch, setModeSwitch] = createSignal<ModeSwitch>();
  const modeText = text.dialogue.mode;
  const modeOptions = () => {
    const tab = terminal();
    if (
      props.sandbox ||
      (stoppedRole() && props.controls.managedLaunchFor(tab))
    )
      return [];
    return dialogueModes(tab);
  };
  const modeInDialogue = () =>
    terminal()?.state === "running" &&
    modeOptions().length > 0 &&
    dialogueShown() &&
    !terminalShown();
  const activityForTab = () => {
    const activity = managedActivity();
    const tab = terminal();
    return activity?.client === client() &&
      activity?.terminalId === tab?.id &&
      activity?.generation === tab?.generation &&
      activity?.session === tab?.agent?.session.id
      ? activity
      : undefined;
  };
  const queue = () => dialogueQueue(activityForTab()?.status);
  const modeHandover = () => {
    const role = terminal()?.agent?.role_id;
    const handover = role && props.controls.handover(role);
    return Boolean(handover && unfinished(handover));
  };
  const modeBusy = () => busy() || Boolean(modeSwitch()) || modeHandover();
  const waitingMode = () => modeSwitch()?.phase === "waiting";
  const showLetters = () => {
    if (modeSwitch()?.phase === "waiting") setModeSwitch(undefined);
    setTerminalToFocus(undefined);
    setView("letters");
    onSettled(() => {
      if (!props.open || !lettersShown()) return;
      if (window.matchMedia(PHONE_QUERY).matches) {
        revealQuietly(lettersViews, {
          block: "start",
          inline: "nearest",
        });
      }
      focusQuietly(lettersHeading, { preventScroll: true });
    });
  };
  const views = (inRoleHeader: boolean) => {
    const choices = (): readonly RoleView[] => {
      if (!inRoleHeader || !hasLetters()) return roleViews;
      return managed() ? managedRoleViews : teamRoleViews;
    };
    return (
      <div
        class="role-views"
        hidden={!inRoleHeader && wide()}
        role="group"
        ref={(element) => {
          if (inRoleHeader) lettersViews = element;
        }}
        aria-label={
          handStartedDialogue()
            ? text.dialogue.standaloneViews
            : text.dialogue.views
        }
      >
        <For each={choices()}>
          {(name) => (
            <button
              type="button"
              data-view={name}
              class={selectedView() === name ? "primary" : "quiet"}
              aria-pressed={selectedView() === name ? "true" : "false"}
              onClick={() => {
                if (name === "letters") showLetters();
                else if (inRoleHeader && name === "dialogue") showDialogue();
                else if (lettersShown() || (compact() && !wide())) {
                  if (name === "terminal") showScreen();
                  else showDialogue();
                } else setView(name);
              }}
            >
              {name === "terminal"
                ? text.dialogue.terminalView
                : name === "dialogue"
                  ? text.dialogue.dialogueView
                  : text.letters.title}
            </button>
          )}
        </For>
      </div>
    );
  };
  // Terminal snapshots can update while a reader is scrolled to the page end.
  const roleViewSwitch = () => views(true);
  function switchDialogueMode(id: string, managed: boolean) {
    const tab = terminal();
    const connected = client();
    const session = tab?.agent?.session.id;
    if (
      !props.open ||
      !connected ||
      modeBusy() ||
      tab?.id !== id ||
      !session ||
      !modeOptions().includes(managed)
    )
      return false;
    if (!terminalShown() && !dialogueShown())
      setView(tab.state === "running" ? "dialogue" : "terminal");
    setModeSwitch({
      client: connected,
      terminalId: tab.id,
      generation: tab.generation,
      session,
      managed,
      running: tab.state === "running",
      thresholdAccount: stoppedThresholdAccount(
        tab,
        props.controls,
        props.sandbox,
      ),
      arrival: props.controls.modeArrival(),
      phase: "waiting",
    });
    return true;
  }
  const sameModeSource = (
    intent: ModeSwitch,
    tab: Common_Terminal | undefined,
  ) =>
    props.open &&
    client() === intent.client &&
    !props.controls.elsewhere() &&
    !modeHandover() &&
    !lettersShown() &&
    tab?.id === intent.terminalId &&
    tab.generation === intent.generation &&
    tab.agent?.session.id === intent.session &&
    stoppedThresholdAccount(tab, props.controls, props.sandbox) ===
      intent.thresholdAccount &&
    (tab.state === "running") === intent.running &&
    (!intent.running || dialogueShown()) &&
    modeOptions().includes(intent.managed);

  /** Undefined keeps waiting. Null means the original page or session left. */
  const readyModeRole = (intent: ModeSwitch) => {
    const tab = terminal();
    if (!sameModeSource(intent, tab)) return null;
    if (busy() || !tab?.agent) return;
    if (intent.running) {
      const activity = activityForTab();
      const status = activity?.status;
      if (!status?.online || status === intent.after || activity?.sending)
        return;
      const { sendable } = dialogueQueue(status);
      const state = tab.agent.state;
      if (
        (state !== "waiting_input" && state !== "at_limit") ||
        status.approval ||
        sendable > 0 ||
        status.current?.state === "submitting" ||
        status.current?.state === "running" ||
        status.current?.state === "unknown"
      )
        return;
    }
    return tab.agent.role_id;
  };
  createEffect(
    () => {
      const intent = modeSwitch();
      return intent?.phase === "waiting" ? readyModeRole(intent) : undefined;
    },
    () => {
      const intent = modeSwitch();
      if (intent?.phase !== "waiting") return;
      const role = readyModeRole(intent);
      if (role === null) {
        setModeSwitch(undefined);
        return;
      }
      if (!role) return;
      let opened = false;
      const resumed = (
        result: Common_Terminal,
        managed: boolean,
        arrival = intent.arrival,
      ) => {
        if (
          opened ||
          !props.open ||
          client() !== intent.client ||
          props.controls.elsewhere() ||
          terminal()?.id !== intent.terminalId ||
          result.agent?.notes.includes("managed_dialogue") !== managed ||
          !props.controls.watchModeVerification(intent, result)
        )
          return;
        opened = true;
        if (!props.controls.sameModeView(arrival)) return;
        const moved = movedOn(arrival.from);
        if (managed) setView("dialogue");
        else props.controls.revealTerminal();
        if (moved) return;
        if (managed) {
          showDialogue();
        } else {
          const viewRevision = props.controls.roleViewRevision();
          setTerminalToFocus({
            id: result.id,
            from: arrival.from,
            viewRevision,
          });
          onSettled(() => {
            if (
              props.open &&
              terminal()?.id === result.id &&
              props.controls.roleViewRevision() === viewRevision
            )
              revealQuietly(screenRegion, { block: "nearest" });
          });
        }
      };
      const sent: ModeSwitch = { ...intent, phase: "sent", resumed };
      setModeSwitch(sent);
      props.controls.relaunchMode(
        {
          role_id: role,
          expect_generation: intent.generation,
          session: "resume",
          managed: intent.managed,
          ...(intent.thresholdAccount && {
            expect_account_id: intent.thresholdAccount,
          }),
          ...(intent.running ? { wait_ms: MODE_SWITCH_WAIT_MS } : {}),
        },
        ({ terminal: result }, managed, arrival) =>
          resumed(result, managed, arrival),
        (idleRefused) => {
          if (modeSwitch() !== sent) return;
          setModeSwitch(
            idleRefused && intent.running && sameModeSource(intent, terminal())
              ? { ...intent, after: activityForTab()?.status }
              : undefined,
          );
        },
      );
    },
  );
  // A terminal update can publish the successor before the relaunch reply.
  createEffect(
    () => {
      const intent = modeSwitch();
      const tab = terminal();
      return intent?.phase === "sent" &&
        tab?.generation === intent.generation + 1 &&
        (tab.state === "starting" || tab.state === "running")
        ? tab
        : undefined;
    },
    (tab) => {
      const intent = modeSwitch();
      if (tab && intent?.phase === "sent") intent.resumed(tab, intent.managed);
    },
  );
  let modeBack: HTMLButtonElement | undefined;
  const modeActions = (tab: () => Common_Terminal) => (
    <div class="dialogue-mode">
      <div class="dialogue-mode-buttons">
        <For each={modeOptions()}>
          {(managed) => (
            <button
              type="button"
              class="quiet"
              ref={(button) => {
                requireFreshEnter(button);
                if (!managed) modeBack = button;
              }}
              disabled={modeBusy()}
              onClick={() => switchDialogueMode(tab().id, managed)}
            >
              {dialogueModeLabel(tab(), managed)}
            </button>
          )}
        </For>
        <Show when={waitingMode()}>
          <button
            type="button"
            class="quiet"
            onClick={() => {
              setModeSwitch(undefined);
              onSettled(() => {
                if (props.open) focusQuietly(modeBack);
              });
            }}
          >
            {modeText.cancel}
          </button>
        </Show>
      </div>
      <Show when={waitingMode()}>
        <p class="dialogue-note" role="status">
          {modeText.wait}
        </p>
      </Show>
      <Show when={tab().state === "running" && queue().sendable > 0}>
        <p class="dialogue-note">{modeText.queue}</p>
      </Show>
      <Show when={tab().state === "running" && queue().held > 0}>
        <p class="dialogue-note">{modeText.held}</p>
      </Show>
    </div>
  );
  // ADE-279: the stopped generation whose transcript is open. Another stop,
  // another tab or leaving «Терминалы» closes it, so a return finds it shut.
  const transcriptId = createUniqueId();
  let transcriptButton: HTMLButtonElement | undefined;
  const [transcriptFor, setTranscriptFor] = createSignal<string>();
  let visited: string | undefined;
  createEffect(
    () => (props.open ? terminal()?.id : undefined),
    (current) => {
      if (current !== visited) {
        if (terminalToFocus()?.from) setTerminalToFocus(undefined);
        setTranscriptFor(undefined);
      }
      visited = current;
    },
  );
  const transcriptOpen = () => {
    const key = stoppedKey();
    return key !== undefined && transcriptFor() === key;
  };
  const transcriptShown = () => props.open && transcriptOpen() && client();
  const toggleTranscript = () =>
    setTranscriptFor(transcriptOpen() ? undefined : stoppedKey());
  /** Esc in the drawer closes it and gives the focus back to its button. */
  const closeTranscript = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || !transcriptOpen()) return;
    event.preventDefault();
    event.stopPropagation();
    setTranscriptFor(undefined);
    transcriptButton?.focus();
  };
  const [stoppedStart, setStoppedStart] = createSignal<HTMLDivElement>();
  const [stoppedNotes, setStoppedNotes] = createSignal<HTMLDivElement>();
  // Once on entry, including a direct link. A late payer, a resize or an exit
  // while reading the terminal must not take the page away from the reader.
  createChangeEffect(
    () =>
      props.open && !props.sandbox && terminalShown()
        ? terminal()?.id
        : undefined,
    (id) => {
      if (!id || !stoppedRole() || wide() || arriving()) return;
      const input = new AbortController();
      const cancel = () => {
        cancelAnimationFrame(frame);
        input.abort();
      };
      const frame = requestAnimationFrame(() => {
        input.abort();
        const card = stoppedNotes()?.closest<HTMLElement>(".stopped-role");
        if (card && !wide()) revealStoppedCard(card);
      });
      for (const event of ["pointerdown", "wheel", "touchstart", "keydown"])
        window.addEventListener(event, cancel, {
          capture: true,
          passive: true,
          signal: input.signal,
        });
      return cancel;
    },
  );
  /**
   * The refused start of the stopped role on the screen. It stands under the role's card: above
   * the tabs it would push the pressed button off a phone's screen.
   */
  const startRefusal = () => {
    const roleId = stoppedRole() ? terminal()?.agent?.role_id : undefined;
    return roleId && props.controls.pageError()
      ? props.controls.roleRefusal("agent.relaunch", roleId)
      : undefined;
  };
  const stoppedRefusal = () => (terminalShown() ? startRefusal() : undefined);
  const stoppedAnswer = createAnswerView(stoppedRefusal, () =>
    action.running(),
  );
  // An open dialog, a stopped role's card and a role's header answer for themselves.
  const barAnswer = createAnswerView(
    () =>
      !choosing() &&
      !stoppedRefusal() &&
      (props.controls.pageError() || props.controls.managedLaunchFor()) &&
      action.error(),
    () => action.running(),
  );
  /** Right under the buttons: the tabs' line with the header, or what starts the first tab. */
  const barAnswers = () => (
    <>
      <ManagedLaunchNotice controls={props.controls} answer={barAnswer} />
      <Show
        when={
          !props.controls.managedPreparing() &&
          !props.controls.checkingCharges() &&
          !props.controls.awaitingFullLimit()
        }
      >
        <Progress
          action={action}
          what={text[props.controls.activity()]}
          late={props.controls.startLate()}
        />
      </Show>
      <Show when={!stoppedRefusal()}>{operationError(barAnswer.place)}</Show>
      <Show when={props.open && props.controls.checkingMode(terminal())}>
        <p class="dialogue-note" role="status">
          {modeText.verifying}
        </p>
      </Show>
    </>
  );
  /** The single agent's own form stands above the other buttons. */
  const entryRefused = () =>
    Boolean(props.agentEntry && props.controls.startRefusal("agent"));
  const stoppedCard = () => (
    <Show when={stoppedRole() && terminalShown() ? terminal() : undefined}>
      {(current) => (
        <StoppedCard
          terminal={current()}
          client={client()}
          transcript={transcriptShown() ? transcriptId : undefined}
          expanded={transcriptOpen()}
          disabled={!client()}
          onToggle={toggleTranscript}
          buttonRef={(element) => (transcriptButton = element)}
          startRef={setStoppedStart}
          notesRef={setStoppedNotes}
        />
      )}
    </Show>
  );

  // The launchers close the header actions, or stand on their own before
  // a project has any terminals.
  const terminalTools = () => (
    <div class="terminal-tools-slot" ref={setToolbarHost} />
  );
  const newBar = (showRoleEntry = false, toolsInActions = false) => (
    <div class="terminals-bar">
      <Show when={compact() && !showRoleEntry && !toolsInActions}>
        {terminalTools()}
      </Show>
      {/* ADE-1206: in the window «Прикрепить» stands here, so an idle tab
          keeps its rows. A short window has it on the tabs' line. */}
      <Show when={!showRoleEntry && !compact()}>
        <div class="terminal-attach-slot" ref={setAttachHost} />
      </Show>
      <button
        type="button"
        class="quiet terminal-new"
        title={text.create}
        aria-label={text.create}
        disabled={busy()}
        onClick={() =>
          props.controls.createShell((id) => {
            if (props.open) setTerminalToFocus({ id });
          })
        }
      >
        <PlusIcon />
        <span class="terminal-new-label">{text.create}</span>
      </button>
      <MoreMenu label={text.withClient} icon={<ChevronDown />}>
        <label for={checkout}>{text.checkout}</label>
        <Dropdown
          id={checkout}
          class="terminal-checkout"
          label={text.checkout}
          value={props.controls.worktreeId()}
          disabled={busy()}
          options={[
            { value: "", label: text.mainCheckout },
            ...props.controls.worktrees().map((worktree) => ({
              value: worktree.id,
              label: worktree.path,
            })),
          ]}
          onChange={(value) => props.controls.setWorktree(value)}
        />
        <For each={agentPrograms}>
          {(program) => {
            const hintId = createUniqueId();
            return (
              <button
                type="button"
                disabled={
                  busy() || Boolean(choosing()) || launchBlocked(program)
                }
                aria-describedby={
                  launchBlocked(program)
                    ? lineId(agents[program].client)
                    : launchHint(program)
                      ? hintId
                      : undefined
                }
                aria-label={launchName(program)}
                ref={requireFreshEnter}
                onClick={() => setChoosing(program)}
              >
                <ClientMark client={agents[program].client} />
                <span class="terminal-launch-text">
                  {launchName(program)}
                  {/* Named by its label. The line is its description:
                      the account it uses or why it goes without (review
                      2, N2), or the start list's line when it cannot
                      start. */}
                  <Show when={launchHint(program)}>
                    {(hint) => (
                      <span id={hintId} class="terminal-launch-hint">
                        {hint()}
                      </span>
                    )}
                  </Show>
                </span>
              </button>
            );
          }}
        </For>
      </MoreMenu>
      {showRoleEntry && props.roleEntry?.()}
    </div>
  );
  /** The terminals as tabs; on a role's line they come first (ADE-266). */
  const tabList = () => (
    <div
      class="terminal-tabs"
      role="tablist"
      aria-label={text.select}
      ref={(element) => {
        tablistObserver.disconnect();
        tablist = element;
        tablistObserver.observe(element);
        onSettled(updateTabsFade);
      }}
      onScroll={updateTabsFade}
      onKeyDown={moveTab}
    >
      <For each={terminals()} keyed={(item) => item.id}>
        {(item) => {
          const selected = () => item().id === terminal()?.id;
          const name = () => text.option(terminalName(item()), item().position);
          return (
            <button
              type="button"
              role="tab"
              id={tabId(item().id)}
              class={selected() ? "terminal-tab is-active" : "terminal-tab"}
              aria-selected={selected() ? "true" : "false"}
              aria-controls={panelId}
              tabindex={selected() ? 0 : -1}
              data-terminal={item().id}
              data-state={item().state}
              onClick={() => props.controls.setChosen(item().id)}
            >
              <Show when={markOf(item())}>
                {(client) => <ClientMark client={client()} />}
              </Show>
              <span class="terminal-tab-name" title={name()}>
                {name()}
              </span>
            </button>
          );
        }}
      </For>
    </div>
  );

  // ADE-266 B2: what the selected role's Dialogue blocks on, for its header.
  const [dialogueBlock, setDialogueBlock] = createSignal<{
    terminalId: string;
    block: DialogueBlock;
  }>();
  const headerNotice = (terminalId: string) => {
    const current = dialogueBlock();
    return current?.terminalId === terminalId
      ? text.role.blocked[current.block]
      : undefined;
  };

  /** The Dialogue in view asks for the Codex setup, not only for a message. */
  const codexNoticeShown = (terminalId: string) => {
    const current = dialogueBlock();
    return (
      dialogueShown() &&
      current?.terminalId === terminalId &&
      current.block !== "missed" &&
      current.block !== "unavailable"
    );
  };

  /** The selected role's header; on the tabs' line outside the sandbox. */
  const roleHeader = () => (
    <Show when={terminal()?.agent && terminal()?.id} keyed>
      {(id) => {
        const activeAtMount = terminal()!;
        return (
          <RoleTabHeader
            terminal={terminal()?.id === id ? terminal()! : activeAtMount}
            controls={props.controls}
            visible={props.open}
            sandbox={props.sandbox}
            folded={!props.sandbox}
            compact={compact()}
            launchers={
              props.sandbox ? undefined : newBar(false, hasRoleViewSwitch())
            }
            terminalTools={
              compact() && hasRoleViewSwitch() ? terminalTools() : undefined
            }
            viewSwitch={hasRoleViewSwitch() ? roleViewSwitch : undefined}
            notice={headerNotice(id)}
            codexNoticeShown={codexNoticeShown(id)}
            accountPlan={accountPlan}
            heldTask={
              core
                ?.heldWork?.()
                .find((work) => work.role_id === terminal()?.agent?.role_id)
                ?.task
            }
            onDialog={
              props.sandbox || !hasTerminalView() ? undefined : showDialogue
            }
            onModeSwitch={
              lettersShown()
                ? undefined
                : (mode) => switchDialogueMode(id, mode)
            }
            modeSwitchBusy={modeBusy()}
            stoppedNotesMount={
              stoppedRole() && terminalShown() ? stoppedNotes() : undefined
            }
            stoppedStartMount={
              stoppedRole() && terminalShown() ? stoppedStart() : undefined
            }
            startRefused={Boolean(startRefusal())}
            onScreen={hasTerminalView() ? showScreen : undefined}
            task={props.taskOf?.(activeAtMount.agent!.role_id)}
            places={props.places}
          />
        );
      }}
    </Show>
  );

  const detectedAccount = () => {
    const account = terminal()?.accounts?.find(
      (binding) => binding.client === detected(),
    );
    return account
      ? props.controls
          .accounts()
          ?.list()
          .find((entry) => entry.id === account.account_id)
      : undefined;
  };
  const standaloneHeader = (current: () => Common_Terminal) => {
    const heading = createUniqueId();
    const standaloneLabel = () =>
      props.single ? strings.team.global.handStarted : text.standalone;
    const foldDetails = () =>
      compact() &&
      detected() &&
      (detectedAccount()?.label ||
        (!props.single &&
          current().state === "running" &&
          props.controls.roleAvailable() &&
          props.standaloneAction));
    const details = (
      <>
        <Show when={detectedAccount()?.label}>
          {(label) => (
            <dl class="role-tab-facts">
              <div class="role-tab-account">
                <dt>{text.role.account}</dt>
                <dd title={label()}>{label()}</dd>
              </div>
              <Show when={accountLimitLabel(detectedAccount(), Date.now())}>
                {(limit) => (
                  <div>
                    <dt>{text.role.limit}</dt>
                    <dd>{limit()}</dd>
                  </div>
                )}
              </Show>
            </dl>
          )}
        </Show>
        <Show when={current().state === "running" && detected()}>
          {(mark) => props.standaloneAction?.(current, mark)}
        </Show>
      </>
    );
    const shellName = () => {
      const program = current().shell.program;
      return program.split(/[\\/]/).at(-1) || program;
    };
    const state = () => {
      const value = current().state;
      return value === "lost"
        ? text.role.lost
        : text.role.state[
            value === "exited" || value === "closed" ? "ended" : value
          ];
    };
    return (
      <section
        class="role-tab-header"
        data-folded=""
        data-standalone=""
        aria-labelledby={heading}
      >
        <div class="role-tab-row">
          <div class="role-tab-who">
            <div class="role-tab-title">
              <h5
                class={detected() ? "visually-hidden" : "terminal-folder"}
                id={heading}
                title={detected() ? undefined : current().cwd}
              >
                {terminalName(current())}
              </h5>
              <Show when={detected()}>
                {(mark) => (
                  <ClientName client={mark()}>{clientNames[mark()]}</ClientName>
                )}
              </Show>
              <span
                class="role-tab-state"
                data-state={current().state}
                title={compact() && detected() ? standaloneLabel() : undefined}
              >
                {state()}
              </span>
              <span
                class={
                  compact() && detected()
                    ? "visually-hidden"
                    : "terminal-standalone"
                }
                title={detected() ? undefined : current().shell.program}
              >
                {detected() ? standaloneLabel() : shellName()}
              </span>
            </div>
            <Show when={!foldDetails()}>{details}</Show>
          </div>
          <div class="role-tab-actions">
            <div class="role-tab-lead">
              <RoleAction
                label={text.close}
                shortLabel={text.closeShort}
                icon={<StopIcon class="role-action-short-icon" />}
                reason={busy() ? busyReason() : undefined}
                run={props.controls.close}
                compact
              />
            </div>
            <Show when={detectedDialogueAvailable()}>
              <TerminalDialogueButton
                back={standaloneBackToTerminal()}
                open={standaloneBackToTerminal() ? showScreen : showDialogue}
              />
            </Show>
            <Show when={foldDetails() || endedAgent()}>
              <MoreMenu
                class={
                  foldDetails()
                    ? "terminal-standalone-menu role-details"
                    : "terminal-standalone-menu"
                }
                label={text.role.more}
              >
                <Show when={foldDetails()}>
                  {/* Keep the menu open while adoption checks the session and
                      shows the reason for a refusal beside the button. */}
                  <div class="terminal-standalone-details">{details}</div>
                </Show>
                <Show when={endedAgent()}>
                  {(ended) => (
                    <>
                      <button
                        type="button"
                        disabled={busy()}
                        aria-describedby={busy() ? respawnReason : undefined}
                        ref={requireFreshEnter}
                        onClick={() => props.controls.respawn(ended())}
                      >
                        {text.respawn}
                      </button>
                      <Show when={busy()}>
                        <small id={respawnReason} class="terminal-launch-hint">
                          {busyReason()}
                        </small>
                      </Show>
                    </>
                  )}
                </Show>
              </MoreMenu>
            </Show>
          </div>
        </div>
        {newBar()}
      </section>
    );
  };

  // ADE-281: the palette opens, starts and closes terminals through the tab,
  // so the new shell takes the keyboard and a launch names its account here.
  let section: HTMLElement | undefined;
  /** The start list has its answer, or there are no accounts to ask. */
  const startsRead = () =>
    !props.controls.accounts() || starts.starts() !== null;
  // ADE-307: the page stays where it is while the tab takes the focus.
  const focusHeading = () =>
    onSettled(() =>
      section?.querySelector<HTMLElement>("h4")?.focus({ preventScroll: true }),
    );
  const host: TerminalsHost = {
    visible: () => Boolean(section && isRendered(section)),
    newTerminal: () =>
      props.controls.createShell((id) => {
        if (props.open) setTerminalToFocus({ id });
      }),
    // Review B2: the start list's answer decides, as it does for the button,
    // so a client that is not installed is not started from the palette. A
    // read that never comes leaves the button's rule: blocked only when known.
    launch(program) {
      whenTrue(startsRead, () => {
        if (!launchBlocked(program) && !busy()) props.controls.launch(program);
        focusHeading();
      });
    },
    launchState(program) {
      if (launchBlocked(program))
        return {
          kind: "unavailable",
          reason: launchHint(program) ?? strings.actions.reasons.notReady,
        };
      if (busy())
        return {
          kind:
            client() && !props.controls.elsewhere() ? "busy" : "unavailable",
          reason: busyReason(),
        };
      if (!startsRead())
        return {
          kind: "busy",
          reason: strings.actions.reasons.checkingClient(
            clientNames[agents[program].client],
          ),
        };
      const hint = launchHint(program);
      return hint ? { kind: "ready", detail: hint } : { kind: "ready" };
    },
    respawn(terminalId) {
      const found = terminals().find((item) => item.id === terminalId);
      if (found) props.controls.respawn(found);
    },
    close(terminalId) {
      const found = terminals().find((item) => item.id === terminalId);
      if (!found) return;
      props.controls.closeTerminal(found);
      focusHeading();
    },
    showTerminal(terminalId, chooseAccountFor, reveal) {
      props.controls.setChosen(terminalId);
      if (reveal) props.controls.revealTerminal();
      else props.controls.leaveLetters();
      if (chooseAccountFor) props.controls.askAccount(chooseAccountFor);
    },
    showLetters(requested) {
      const role = requested.agent?.role_id;
      const find = () =>
        terminals().find((tab) =>
          role ? tab.agent?.role_id === role : tab.id === requested.id,
        );
      whenTrue(
        () => Boolean(find()),
        () => {
          const target = find();
          if (!props.open || !target?.agent || props.single || props.sandbox)
            return;
          props.controls.setChosen(target.id);
          showLetters();
        },
      );
    },
    busy,
    current: terminal,
    roleTab: props.controls.roleTab,
    switchDialogueMode,
  };
  createEffect(
    () => props.controls.projectId(),
    (projectId) => terminalsHosts.register(projectId, host),
  );

  return (
    <section
      class="project-terminals"
      aria-labelledby={heading}
      ref={(element) => (section = element)}
    >
      {/* ADE-266: the selected project tab already names the page. */}
      <h4 id={heading} class="visually-hidden" tabindex="-1">
        {text.projectTitle}
      </h4>
      <Show when={!props.sandbox}>
        {props.agentEntry?.()}
        <Show when={!terminal() && entryRefused()}>{barAnswers()}</Show>
        <Show when={choosing()} keyed>
          {(program) => (
            <TerminalSessionDialog
              controls={props.controls}
              program={program}
              single={Boolean(props.single)}
              freshLabel={launchName(program)}
              operationError={() => operationError()}
              programBlock={
                launchBlocked(program) ? launchHint(program) : undefined
              }
              close={() => setChoosing(undefined)}
            />
          )}
        </Show>
        <Show when={!terminal()}>{newBar(true)}</Show>
        <Show when={props.controls.accounts()}>
          <div class="visually-hidden">
            <StartAccounts starts={starts.starts()} lineId={lineId} />
          </div>
        </Show>
      </Show>
      <Show when={!terminal() && !entryRefused()}>{barAnswers()}</Show>
      <Show
        when={props.sandbox}
        fallback={
          <Show when={!terminal() && client() && !action.running()}>
            <p class="muted terminals-empty">
              {props.single
                ? text.single.terminalsEmpty
                : text.empty(props.agentTab)}
            </p>
          </Show>
        }
      >
        <div
          class="project-terminal-actions"
          role="group"
          aria-label={strings.core.sandbox.roles}
        >
          <For each={terminals().filter((item) => item.agent)}>
            {(item) => (
              <button
                type="button"
                class={item.id === terminal()?.id ? "primary" : "quiet"}
                aria-pressed={item.id === terminal()?.id ? "true" : "false"}
                onClick={() => props.controls.setChosen(item.id)}
              >
                {terminalName(item)} · {roleStateLabel(item)}
              </button>
            )}
          </For>
        </div>
      </Show>
      {/* Keep the tab buttons mounted as selection changes so keyboard focus
          stays in the tab list. */}
      <Show when={!props.sandbox && Boolean(terminal())}>
        <div
          class="terminal-head"
          data-role={isRole() ? "" : undefined}
          data-compact={compact() ? "" : undefined}
        >
          <div class="terminal-tabs-row">
            {tabList()}
            <Show when={compact()}>
              <div class="terminal-attach-slot" ref={setAttachHost} />
            </Show>
            <Show when={props.controls.accounts()} keyed>
              {(accounts) => (
                <Show when={terminal()}>
                  {(current) => (
                    <TabAccountsMenu
                      actions={accounts}
                      terminal={current()}
                      starts={starts.starts()}
                      clients={agentClients}
                    />
                  )}
                </Show>
              )}
            </Show>
            {props.roleEntry?.()}
          </div>
          {roleHeader()}
          <Show when={!isRole() && terminal()}>{standaloneHeader}</Show>
        </div>
      </Show>
      <Show when={terminal()}>{barAnswers()}</Show>
      <div
        class="terminal-panel"
        id={panelId}
        role={props.sandbox ? undefined : "tabpanel"}
        aria-labelledby={
          !props.sandbox && terminal() ? tabId(terminal()?.id ?? "") : undefined
        }
      >
        <Show when={props.sandbox}>{roleHeader()}</Show>
        <Show
          when={
            isRole() &&
            !managed() &&
            !lettersShown() &&
            !props.sandbox &&
            props.open &&
            terminal()?.id
          }
          keyed
        >
          {(id) => (
            <PreviousMessages
              client={client}
              terminalId={id}
              generation={terminal()!.generation}
            />
          )}
        </Show>
        <Show when={standaloneViews()}>{views(false)}</Show>
        <Show when={props.open && lettersShown() && roleId()} keyed>
          {(id) => (
            <AgentLettersSection
              client={client()}
              supported={Boolean(client() && offersTasks(client()!))}
              projectId={props.controls.projectId()}
              roleId={id}
              partyName={(party) =>
                party === id && terminal()
                  ? terminalName(terminal()!)
                  : props.letterNameOf?.(party)
              }
              taskKey={(taskId) => props.letterTaskKey?.(taskId)}
              openTask={props.openLetterTask}
              headingRef={(element) => (lettersHeading = element)}
            />
          )}
        </Show>
        <div
          class="role-view"
          hidden={lettersShown()}
          data-split={splitView() ? "" : undefined}
          data-role={isRole() && !props.sandbox ? "" : undefined}
          data-managed={managed() ? "" : undefined}
        >
          <div
            class="role-view-terminal"
            hidden={!terminalShown()}
            ref={(element) => (screenRegion = element)}
          >
            {stoppedCard()}
            <OwnerAttachments
              project={props.controls.projectId()}
              terminal={terminal()}
              client={client()}
              connected={props.controls.connected()}
              active={Boolean(
                props.open &&
                terminalShown() &&
                !stoppedRole() &&
                !props.sandbox,
              )}
              insert={attachmentInput()}
              onPasteReady={(paste) => {
                pastePictures = paste;
                return () => {
                  if (pastePictures === paste) pastePictures = undefined;
                };
              }}
              compact={compact()}
              buttonHost={attachHost()}
              dropRegion={() => screenRegion}
            />
            <Show when={waiting && codexSetup().length > 0 && terminal()}>
              {(tab) => (
                <div class="codex-setup-notice">
                  <p>
                    {codexAsksAboutHooks(tab()) ||
                    tab().waits?.reason === "permission"
                      ? strings.waiting.answerInTerminal
                      : strings.waiting.codexStarts.setup}
                  </p>
                  <For each={codexSetup()} keyed={(start) => start.id}>
                    {(start) => (
                      <CodexStartActions
                        start={start()}
                        waiting={waiting!}
                        setupTerminal
                        onCancel={() => setCodexCancelled(tab().id)}
                      />
                    )}
                  </For>
                </div>
              )}
            </Show>
            <Show
              when={codexCancelled() === terminal()?.id && codexCancelled()}
            >
              <p role="status">{strings.waiting.codexStarts.cancelled}</p>
            </Show>
            <Show when={stoppedRefusal()}>
              {(error) => (
                <div
                  class="stopped-answer press-answer"
                  ref={stoppedAnswer.place}
                >
                  <StartError
                    controls={props.controls}
                    error={error()}
                    texts={moveErrorText}
                  />
                </div>
              )}
            </Show>
            <Show when={transcriptShown()} keyed>
              {(connected) => {
                const ended = terminal()!;
                return (
                  <div class="transcript-drawer" onKeyDown={closeTranscript}>
                    <TerminalTranscript
                      id={transcriptId}
                      terminalId={ended.id}
                      generation={ended.generation}
                      client={connected}
                    />
                  </div>
                );
              }}
            </Show>

            <Show
              when={(() => {
                const roleId = terminal()?.agent?.role_id;
                return roleId && props.controls.handover(roleId)?.input_held;
              })()}
            >
              <p class="handover-held" role="status">
                {strings.handover.inputHeld}
              </p>
            </Show>
            <Show
              when={
                props.open && terminalShown() && !stoppedRole()
                  ? client()
                  : undefined
              }
              keyed
              fallback={
                <Show
                  when={
                    props.open &&
                    !client() &&
                    (!terminal() || (terminalShown() && !stoppedRole()))
                  }
                >
                  <p class="muted terminals-empty" role="status">
                    {strings.handover.disconnected}
                  </p>
                </Show>
              }
            >
              {(connected) => (
                <Show when={view()}>
                  {(current) => (
                    <TerminalView
                      client={connected}
                      terminalId={current().id}
                      generation={current().generation}
                      agent={current().agent}
                      role={isRole()}
                      agentRuns={agentRuns()}
                      toolbarHost={
                        compact() &&
                        (!isRole() || selectedView() === "terminal")
                          ? toolbarHost()
                          : undefined
                      }
                      waits={terminal()?.waits}
                      agentState={terminal()?.agent?.state}
                      label={text.screen}
                      focusRequested={
                        terminalToFocus()?.id === current().id ||
                        agentToFocus() !== undefined
                      }
                      mayFocus={() => {
                        const started = agentToFocus();
                        const request = terminalToFocus();
                        const from = request?.from;
                        const revision = request?.viewRevision;
                        return (
                          (revision === undefined ||
                            revision === props.controls.roleViewRevision()) &&
                          (!from || !movedOn(from)) &&
                          (!started || startMayFocus(started))
                        );
                      }}
                      onFocusHandled={() => {
                        setTerminalToFocus(undefined);
                        props.controls.clearStartedAgent();
                      }}
                      ended={sessionEnded()}
                      initiallyDetached={
                        detachedTerminals.get(current().id) ===
                        (isRole() ? current().generation : 0)
                      }
                      onPastePictures={(files) =>
                        pastePictures?.(files) ?? false
                      }
                      onAttachmentInput={(insert) => {
                        setAttachmentInput(() => insert);
                        return () =>
                          setAttachmentInput((current) =>
                            current === insert ? undefined : current,
                          );
                      }}
                      onDetachChange={(detached) => {
                        if (detached)
                          detachedTerminals.set(
                            current().id,
                            isRole() ? current().generation : 0,
                          );
                        else detachedTerminals.delete(current().id);
                      }}
                    />
                  )}
                </Show>
              )}
            </Show>
          </div>
          <Show when={isRole() && !props.sandbox && props.open && terminal()}>
            {(current) => (
              <div
                class="role-view-dialogue"
                hidden={!dialogueShown()}
                ref={(element) => (dialogueRegion = element)}
              >
                <DialoguePane
                  visible={dialogueShown()}
                  client={client}
                  terminalId={() => current().id}
                  firstMessage={() => {
                    const tab = current();
                    return awaitsFirstMessage(tab)
                      ? { sentAt: submittedAt(tab.id, tab.generation) }
                      : undefined;
                  }}
                  onBlock={(block) =>
                    setDialogueBlock(
                      block ? { terminalId: current().id, block } : undefined,
                    )
                  }
                  stopped={
                    current().state === "exited" || current().state === "lost"
                  }
                  grown={() => props.controls.dialogueUpdate(current().id)}
                  reread={props.controls.dialogueSnapshots}
                  managed={managed()}
                  headerActions={
                    <Show when={modeInDialogue()}>{modeActions(current)}</Show>
                  }
                  ended={endedUnreported(current().agent)}
                  nudge={() => {
                    const agent = current().agent;
                    return `${current().generation}:${agent?.state}:${agent?.session.verification}:${agent?.session.id}:${agent?.notes.includes("launch_shape")}:${props.controls.dialogueResync()}`;
                  }}
                >
                  <Show when={managed() ? current().id : undefined} keyed>
                    {(id) => (
                      <ManagedComposer
                        client={client}
                        terminal={current()}
                        terminalId={id}
                        starting={
                          modeSwitch()?.phase === "sent" ||
                          props.controls.managedLaunchFor(current())?.state ===
                            "preparing"
                        }
                        onActivity={setManagedActivity}
                      />
                    )}
                  </Show>
                </DialoguePane>
              </div>
            )}
          </Show>
          <Show when={!props.sandbox && props.open && detectedKey()} keyed>
            {(key) => {
              const id = terminal()!.id;
              return (
                <div
                  class="role-view-dialogue"
                  hidden={!detectedDialogueAvailable() || !dialogueShown()}
                  ref={(element) => (dialogueRegion = element)}
                >
                  <DialoguePane
                    visible={detectedDialogueAvailable() && dialogueShown()}
                    client={() =>
                      client()?.welcome.features.includes("agents")
                        ? client()
                        : undefined
                    }
                    terminalId={() => id}
                    stopped={sessionEnded()}
                    grown={() => props.controls.dialogueUpdate(id)}
                    reread={props.controls.dialogueSnapshots}
                    nudge={() =>
                      [
                        props.controls.dialogueResync(),
                        handRecordPath(),
                      ] as const
                    }
                    waitingForRecord={() =>
                      handStartedDialogue() &&
                      !props.controls.dialogueUpdate(id)
                    }
                    onAvailable={(available) => {
                      setTranscriptAvailableFor((current) =>
                        available ? key : current === key ? undefined : current,
                      );
                    }}
                  />
                </div>
              );
            }}
          </Show>
        </div>
      </div>
    </section>
  );
}
