import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  lazy,
  onSettled,
} from "solid-js";
import type { CoreActions } from "../data/projects-source";
import type { Args, Result } from "../ipc/wire";
import { CoreError, prepareOperation } from "../ipc/client";
import type {
  Common_AccountClient,
  Common_AccountMove,
  Common_AdapterHandover,
  Common_Terminal,
} from "../ipc/wire.generated";
import { ClientMark } from "../clients/ClientMark";
import { Dropdown } from "../shell/Dropdown";
import { MoreMenu } from "../shell/MoreMenu";
import { PlusIcon } from "../shell/icons";
import { strings } from "../strings";
import {
  agentClients,
  agentLaunchError,
  agentLaunchRequest,
  agentPrograms,
  agents,
  terminalAgent,
  type AgentProgram,
} from "../terminal/agents";
import {
  StartAccounts,
  TabAccountsMenu,
  createStarts,
  startHint,
} from "../accounts/StartAccounts";
import { DialoguePane } from "../dialogue/DialoguePane";
import { ManagedComposer } from "../dialogue/ManagedComposer";
import { createWide } from "../dialogue/wide";
import { ErrorMessage, Progress, createAction } from "./parts";
import { moveErrorText, withMove, type Moves } from "./moves";
import { newerHandover, unfinished } from "./handover";
import { RoleTabHeader, UnreadMail } from "./RoleTabHeader";
import { terminalsHosts, whenTrue, type TerminalsHost } from "../actions/hosts";
import { isRendered } from "../format";

const TerminalView = lazy(async () => ({
  default: (await import("../terminal/view")).TerminalView,
}));
const TerminalTranscript = lazy(async () => ({
  default: (await import("../terminal/Transcript")).TerminalTranscript,
}));
const text = strings.terminal;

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

function StoppedRole(props: {
  terminal: Common_Terminal;
  client: ReturnType<ProjectTerminalActions["client"]>;
}) {
  const id = createUniqueId();
  const [expanded, setExpanded] = createSignal(false);
  return (
    <div class="stopped-role">
      <div class="stopped-role-actions">
        <p role="status">{stoppedRoleLabel(props.terminal)}</p>
        <button
          type="button"
          class="quiet"
          aria-expanded={expanded() ? "true" : "false"}
          aria-controls={expanded() && props.client ? id : undefined}
          disabled={!props.client}
          onClick={() => setExpanded((open) => !open)}
        >
          {expanded() ? text.transcript.hide : text.transcript.show}
        </button>
      </div>
      <Show when={expanded() && props.client} keyed>
        {(client) => (
          <TerminalTranscript
            id={id}
            terminalId={props.terminal.id}
            generation={props.terminal.generation}
            client={client}
          />
        )}
      </Show>
    </div>
  );
}

export function createProjectTerminals(
  core: CoreActions,
  projectId: () => string,
) {
  const route = new URLSearchParams(location.search);
  const [chosen, setChosen] = createSignal(
    route.get("project") === projectId()
      ? (route.get("terminal") ?? undefined)
      : undefined,
  );
  const [chosenWorktree, setWorktree] = createSignal("");
  // ADE-83: below the width for both, a role tab shows its terminal or its dialogue.
  const [roleView, setRoleView] = createSignal<"terminal" | "dialogue">(
    "terminal",
  );
  const [activity, setActivity] = createSignal<
    "creating" | "launching" | "closing" | "changingRole"
  >("creating");
  const [attemptedAgent, setAttemptedAgent] = createSignal<AgentProgram>();
  const [relaunchFailure, setRelaunchFailure] = createSignal<{
    args: Args<"agent.relaunch">;
    error: unknown;
  }>();
  const action = createAction(core);
  const client = () => core.terminalClient();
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
  const busy = () => !client() || action.running();
  const roleTab = () => terminals().find((item) => item.agent);
  const roleAvailable = () =>
    client()?.welcome.features.includes("agents") ?? false;

  function managedVersionError() {
    const failed = relaunchFailure();
    const error = action.error();
    if (
      !failed ||
      failed.error !== error ||
      !(error instanceof CoreError) ||
      error.code !== "unsupported"
    )
      return;
    const { args } = failed;
    const details = error.payload.details;
    if (
      details.what !== "managed_dialogue" ||
      details.reason !== "client_version" ||
      typeof details.supported_version !== "string"
    )
      return;
    return {
      installed:
        typeof details.installed_version === "string"
          ? details.installed_version
          : null,
      supported: details.supported_version,
      args: {
        role_id: args.role_id,
        expect_generation: args.expect_generation,
        session:
          details.terminal_resume_supported === false ? "new" : args.session,
        ...(args.account_id ? { account_id: args.account_id } : {}),
        managed: false,
      } satisfies Args<"agent.relaunch">,
    };
  }

  function managedVersionFor(tab: Common_Terminal) {
    const refusal = managedVersionError();
    return refusal?.args.role_id === tab.agent?.role_id &&
      refusal?.args.expect_generation === tab.generation
      ? refusal
      : undefined;
  }

  function runRoleInTerminal(tab: Common_Terminal) {
    const refusal = managedVersionFor(tab);
    if (refusal)
      mutateRole("agent.relaunch", refusal.args, () => setRoleView("terminal"));
  }

  const operationError = () => (managedVersionError() ? null : action.error());

  function mutateRole<
    K extends "agent.start" | "agent.relaunch" | "agent.stop" | "role.remove",
  >(
    op: K,
    args: Args<K>,
    onSuccess?: (result: Result<K>) => void,
    onFailure?: () => void,
  ) {
    const connected = client();
    if (!connected || busy()) return;
    setAttemptedAgent(undefined);
    setRelaunchFailure(undefined);
    setActivity("changingRole");
    void action
      .run(async (track) => {
        const operation = prepareOperation(op, args);
        track(operation.opId);
        const result = await operation
          .attempt(connected)
          .catch((error: unknown) => {
            if (op === "agent.relaunch" && "session" in args)
              setRelaunchFailure({ args, error });
            throw error;
          });
        if ("terminal" in result) setChosen(result.terminal.id);
        onSuccess?.(result);
      })
      .then((ok) => {
        if (!ok) onFailure?.();
      });
  }

  function create(
    input: Args<"terminal.create">,
    agent?: AgentProgram,
    onCreated?: (id: string) => void,
  ) {
    if (busy()) return;
    setAttemptedAgent(agent);
    setActivity(agent ? "launching" : "creating");
    void action.run(async (track) => {
      const created = await core.createTerminal(input, track);
      setChosen(created.id);
      onCreated?.(created.id);
    });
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
  // Without the roles topic, `role.list` is read when a role tab changes and
  // each second while a handover is unfinished.
  const [handoverTick, setHandoverTick] = createSignal(0);
  createEffect(
    () => {
      if (liveRoles() !== null) return null;
      const connected = client();
      if (!connected || !roleAvailable()) return null;
      const tabs = terminals()
        .filter((item) => item.agent)
        .map((item) => `${item.id}:${item.generation}:${item.state}`)
        .join(",");
      return `${connected.welcome.core.instance_id}|${projectId()}|${tabs}|${handoverTick()}`;
    },
    (source) => {
      const connected = client();
      if (source === null || !connected) return;
      let live = true;
      connected
        .request("role.list", { project_id: projectId() })
        .then(({ roles }) => {
          if (!live) return;
          for (const role of roles) rememberHandover(role.id, role.handover);
        })
        .catch(() => undefined);
      return () => {
        live = false;
      };
    },
  );
  // A handover's operations run outside the project's action: a wait for the
  // agent's pause or its note takes minutes, and «Остановить» stays available
  // meanwhile (handover.md 3.1).
  const [handoverWork, setHandoverWork] = createSignal<
    ReadonlyMap<string, { running: boolean; error?: unknown }>
  >(new Map());
  const setWork = (
    roleId: string,
    work: { running: boolean; error?: unknown } | undefined,
  ) =>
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
    } = {},
  ) {
    const connected = client();
    if (!connected || handoverWork().get(roleId)?.running) return;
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
        setWork(
          roleId,
          handlers.onFailure ? undefined : { running: false, error },
        );
        setHandoverTick((count) => count + 1);
        handlers.onFailure?.(error);
      },
    );
  }

  function moveAccount(
    args: Args<"account.move">,
    onSuccess?: () => void,
    onFailure?: () => void,
  ) {
    const connected = client();
    if (!connected || busy()) return;
    setAttemptedAgent(undefined);
    setActivity("changingRole");
    void action
      .run(async (track) => {
        const operation = prepareOperation("account.move", args);
        track(operation.opId);
        setMoved((await operation.attempt(connected)).move);
        onSuccess?.();
      })
      .then((ok) => {
        if (!ok) onFailure?.();
      });
  }

  function closeTerminal(current: Common_Terminal) {
    if (busy()) return;
    setAttemptedAgent(undefined);
    setActivity("closing");
    void action.run((track) => core.closeTerminal(current, track));
  }

  function close() {
    const current = terminal();
    if (current) closeTerminal(current);
  }

  function respawn(current: Common_Terminal) {
    if (busy()) return;
    setAttemptedAgent(terminalAgent(current));
    setActivity("launching");
    void action.run((track) => core.respawnTerminal(current, track));
  }

  const accounts = () => core.accounts();

  return {
    projectId,
    /** The core's accounts, when it negotiated them (accounts.md 6.1). */
    accounts,
    action,
    operationError,
    activity,
    attemptedAgent,
    busy,
    client,
    terminal,
    terminals,
    roleAvailable,
    roleTab,
    mutateRole,
    managedVersionFor,
    runRoleInTerminal,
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
    clearHandoverError: (roleId: string) => setWork(roleId, undefined),
    restoredRoles: core.restoredRoles,
    worktrees,
    worktreeId,
    setWorktree,
    setChosen,
    roleView,
    setRoleView,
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
    // Review B1: a plain agent CLI tab; the project's role starts only from
    // «Обзор» or «Агенты».
    launch: (program: AgentProgram) =>
      create(
        agentLaunchRequest(program, projectId(), worktreeId() || null),
        program,
      ),
  };
}

export type ProjectTerminalActions = ReturnType<typeof createProjectTerminals>;

export function ProjectTerminals(props: {
  controls: ProjectTerminalActions;
  open: boolean;
  sandbox?: true;
  /** The tab whose «Запустить» starts the project's agent, for the empty line. */
  agentTab: string;
}) {
  const heading = createUniqueId();
  const panelId = createUniqueId();
  const checkout = createUniqueId();
  const tabId = (terminalId: string) => `${panelId}-${terminalId}`;
  // The project keeps the user's choices while the terminal stream is closed.
  const detachedTerminals = new Map<string, number>();
  const [shellToFocus, setShellToFocus] = createSignal<string>();
  createEffect(
    () => props.open,
    (open) => {
      if (!open) setShellToFocus(undefined);
    },
  );
  const { action, busy, terminal, terminals, client } = props.controls;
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
  const endedAgent = () => {
    const current = terminal();
    return current &&
      (current.state === "exited" || current.state === "lost") &&
      !current.agent &&
      terminalAgent(current)
      ? current
      : null;
  };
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

  // ADE-73: the agent starts on «Обзор» or «Агенты»; here a terminal, plain
  // or running a client's CLI with the account the line under it names.
  const launchName = (program: AgentProgram) =>
    strings.shell.palette.actions[agents[program].command];
  const markOf = (item: Common_Terminal): Common_AccountClient | undefined => {
    const each = terminalAgent(item);
    return item.agent?.client ?? (each ? agents[each].client : undefined);
  };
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
  const roleViews = ["terminal", "dialogue"] as const;
  const isRole = () => Boolean(terminal()?.agent);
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
  const terminalShown = () =>
    !managed() &&
    (props.sandbox ||
      !isRole() ||
      wide() ||
      props.controls.roleView() === "terminal");
  const dialogueShown = () =>
    managed() || wide() || props.controls.roleView() === "dialogue";
  let dialogueRegion: HTMLDivElement | undefined;
  let screenRegion: HTMLDivElement | undefined;
  /** control.md 6.4: «Открыть вкладку», the tab's own screen in view. */
  const showScreen = () => {
    props.controls.setRoleView("terminal");
    onSettled(() => {
      screenRegion?.scrollIntoView({ block: "nearest" });
      screenRegion?.querySelector<HTMLElement>("textarea")?.focus();
    });
  };
  /** «Диалог» in the role tab's header: the dialogue in view, and the keyboard in it. */
  const showDialogue = () => {
    props.controls.setRoleView("dialogue");
    onSettled(() =>
      dialogueRegion?.querySelector<HTMLElement>('[role="log"]')?.focus(),
    );
  };

  // ADE-281: the palette opens, starts and closes terminals through the tab,
  // so the new shell takes the keyboard and a launch names its account here.
  let section: HTMLElement | undefined;
  /** The start list has its answer, or there are no accounts to ask. */
  const startsRead = () =>
    !props.controls.accounts() || starts.starts() !== null;
  const focusHeading = () =>
    onSettled(() => section?.querySelector<HTMLElement>("h4")?.focus());
  const host: TerminalsHost = {
    visible: () => Boolean(section && isRendered(section)),
    newTerminal: () =>
      props.controls.createShell((id) => {
        if (props.open) setShellToFocus(id);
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
          kind: client() ? "busy" : "unavailable",
          reason: client() ? text.role.busy : text.role.disconnected,
        };
      if (!startsRead())
        return {
          kind: "busy",
          reason: strings.actions.reasons.checkingClient,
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
    showTerminal: (terminalId) => props.controls.setChosen(terminalId),
    busy,
    current: terminal,
    roleTab: props.controls.roleTab,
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
      <h4 id={heading} tabindex="-1">
        {text.projectTitle}
      </h4>
      <Show when={!props.sandbox}>
        <div class="terminals-bar">
          <button
            type="button"
            class="quiet terminal-new"
            disabled={busy()}
            onClick={() =>
              props.controls.createShell((id) => {
                if (props.open) setShellToFocus(id);
              })
            }
          >
            <PlusIcon />
            {text.create}
          </button>
          <MoreMenu label={text.withClient}>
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
                    disabled={busy() || launchBlocked(program)}
                    aria-describedby={
                      launchBlocked(program)
                        ? lineId(agents[program].client)
                        : launchHint(program)
                          ? hintId
                          : undefined
                    }
                    aria-label={launchName(program)}
                    onClick={() => props.controls.launch(program)}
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
        </div>
        <Show when={props.controls.accounts()}>
          <div class="visually-hidden">
            <StartAccounts starts={starts.starts()} lineId={lineId} />
          </div>
        </Show>
      </Show>
      <Progress action={action} what={text[props.controls.activity()]} />
      <Show when={props.controls.operationError()}>
        {(error) => (
          <Show
            when={launchError()}
            fallback={<ErrorMessage error={error()} texts={moveErrorText} />}
          >
            {(message) => (
              <div class="core-error" role="alert">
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
      <Show
        when={props.sandbox}
        fallback={
          <Show
            when={terminal()}
            fallback={
              <Show when={client() && !action.running()}>
                <p class="muted terminals-empty">
                  {text.empty(props.agentTab)}
                </p>
              </Show>
            }
          >
            <div class="terminal-tabs-row">
              <div
                class="terminal-tabs"
                role="tablist"
                aria-label={text.select}
                ref={(element) => (tablist = element)}
                onKeyDown={moveTab}
              >
                <For each={terminals()} keyed={(item) => item.id}>
                  {(item) => {
                    const selected = () => item().id === terminal()?.id;
                    return (
                      <button
                        type="button"
                        role="tab"
                        id={tabId(item().id)}
                        class="terminal-tab"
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
                        <span class="terminal-tab-name">
                          {text.option(item().title, item().position)}
                          <UnreadMail shown={item().unread_mail} />
                        </span>
                      </button>
                    );
                  }}
                </For>
              </div>
              <div class="terminal-tab-actions">
                <Show
                  when={!terminal()?.agent && props.controls.accounts()}
                  keyed
                >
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
                <Show when={endedAgent()}>
                  {(current) => (
                    <button
                      type="button"
                      class="primary"
                      disabled={busy()}
                      onClick={() => props.controls.respawn(current())}
                    >
                      {text.respawn}
                    </button>
                  )}
                </Show>
                <Show when={!terminal()?.agent}>
                  <button
                    type="button"
                    class="quiet"
                    disabled={busy()}
                    onClick={props.controls.close}
                  >
                    {text.close}
                  </button>
                </Show>
              </div>
            </div>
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
                {item.title} ·{" "}
                {item.state === "lost"
                  ? text.role.lost
                  : text.role.state[item.agent?.state ?? "unknown"]}
              </button>
            )}
          </For>
        </div>
      </Show>
      <div
        class="terminal-panel"
        id={panelId}
        role={props.sandbox ? undefined : "tabpanel"}
        aria-labelledby={
          !props.sandbox && terminal() ? tabId(terminal()?.id ?? "") : undefined
        }
      >
        <Show when={terminal()?.agent && terminal()?.id} keyed>
          {(id) => {
            const activeAtMount = terminal()!;
            return (
              <RoleTabHeader
                terminal={terminal()?.id === id ? terminal()! : activeAtMount}
                controls={props.controls}
                sandbox={props.sandbox}
                onDialog={props.sandbox || managed() ? undefined : showDialogue}
                onScreen={managed() ? undefined : showScreen}
              />
            );
          }}
        </Show>
        <Show when={isRole() && !managed() && !props.sandbox && client()}>
          <div
            class="role-views"
            role="group"
            aria-label={strings.terminal.dialogue.views}
          >
            <For each={roleViews}>
              {(name) => (
                <button
                  type="button"
                  class={
                    props.controls.roleView() === name ? "primary" : "quiet"
                  }
                  aria-pressed={
                    props.controls.roleView() === name ? "true" : "false"
                  }
                  onClick={() => props.controls.setRoleView(name)}
                >
                  {name === "terminal"
                    ? strings.terminal.dialogue.terminalView
                    : strings.terminal.dialogue.dialogueView}
                </button>
              )}
            </For>
          </div>
        </Show>
        <div
          class="role-view"
          data-role={isRole() ? "" : undefined}
          data-managed={managed() ? "" : undefined}
          data-ended={stoppedRole() ? "" : undefined}
        >
          <div
            class="role-view-terminal"
            hidden={managed()}
            ref={(element) => (screenRegion = element)}
          >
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
            <Show when={props.open && terminalShown() && stoppedKey()} keyed>
              {(key) => {
                const ended = terminal()!;
                return (
                  <StoppedRole
                    terminal={stoppedKey() === key ? terminal()! : ended}
                    client={client()}
                  />
                );
              }}
            </Show>
            <Show
              when={
                props.open && terminalShown() && !stoppedRole()
                  ? client()
                  : undefined
              }
              keyed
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
                      label={text.screen}
                      focusRequested={shellToFocus() === current().id}
                      onFocusHandled={() => setShellToFocus(undefined)}
                      ended={sessionEnded()}
                      initiallyDetached={
                        detachedTerminals.get(current().id) ===
                        (isRole() ? current().generation : 0)
                      }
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
                  client={client}
                  terminalId={() => current().id}
                  stopped={
                    current().state === "exited" || current().state === "lost"
                  }
                  grown={() => props.controls.dialogueUpdate(current().id)}
                  reread={props.controls.dialogueSnapshots}
                  managed={managed()}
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
                      />
                    )}
                  </Show>
                  <Show
                    when={
                      !managed() &&
                      current().state === "exited" &&
                      current().agent?.client === "claude_code" &&
                      current().agent?.session.resumable
                    }
                  >
                    <button
                      type="button"
                      class="quiet managed-enable"
                      disabled={busy()}
                      onClick={() => {
                        const tab = current();
                        if (!tab.agent) return;
                        props.controls.mutateRole("agent.relaunch", {
                          role_id: tab.agent.role_id,
                          expect_generation: tab.generation,
                          session: "resume",
                          managed: true,
                        });
                      }}
                    >
                      {strings.terminal.dialogue.composer.enable}
                    </button>
                  </Show>
                </DialoguePane>
              </div>
            )}
          </Show>
        </div>
      </div>
    </section>
  );
}
