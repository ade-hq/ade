import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  lazy,
  onSettled,
  useContext,
} from "solid-js";
import {
  ProjectsSourceContext,
  type CoreActions,
} from "../data/projects-source";
import type { Args } from "../ipc/wire";
import { CoreError, prepareOperation } from "../ipc/client";
import type {
  Common_AccountClient,
  Common_Terminal,
} from "../ipc/wire.generated";
import { ClientMark } from "../clients/ClientMark";
import { Dropdown, type DropdownOption } from "../shell/Dropdown";
import { MoreIcon, PlayIcon, PlusIcon } from "../shell/icons";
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
  StartOffers,
  TabAccounts,
  createStarts,
  startHint,
} from "../accounts/StartAccounts";
import { ErrorMessage, Progress, createAction } from "./parts";
import { RoleTabHeader } from "./RoleTabHeader";

const TerminalView = lazy(async () => ({
  default: (await import("../terminal/view")).TerminalView,
}));
const text = strings.terminal;

export function createProjectTerminals(
  core: CoreActions,
  projectId: () => string,
) {
  const source = useContext(ProjectsSourceContext);
  const route = new URLSearchParams(location.search);
  const [chosen, setChosen] = createSignal(
    route.get("project") === projectId()
      ? (route.get("terminal") ?? undefined)
      : undefined,
  );
  const [chosenWorktree, setWorktree] = createSignal("");
  const [activity, setActivity] = createSignal<
    "creating" | "launching" | "closing" | "changingRole"
  >("creating");
  const [attemptedAgent, setAttemptedAgent] = createSignal<AgentProgram>();
  const action = createAction(core);
  const client = () => core.terminalClient();
  const worktrees = createMemo(async () =>
    (await source.listWorktrees(projectId())).filter(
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

  function mutateRole<
    K extends "agent.start" | "agent.relaunch" | "agent.stop" | "role.remove",
  >(
    op: K,
    args: Args<K>,
    plainLaunch?: { program: AgentProgram; request: Args<"terminal.create"> },
  ) {
    const connected = client();
    if (!connected || busy()) return;
    setAttemptedAgent(plainLaunch?.program);
    setActivity("changingRole");
    void action.run(async (track) => {
      const operation = prepareOperation(op, args);
      track(operation.opId);
      try {
        const result = await operation.attempt(connected);
        if ("terminal" in result) setChosen(result.terminal.id);
      } catch (error) {
        if (
          !plainLaunch ||
          !(error instanceof CoreError) ||
          error.code !== "no_account" ||
          error.payload.admitted
        )
          throw error;
        setActivity("launching");
        const created = await core.createTerminal(plainLaunch.request, track);
        setChosen(created.id);
      }
    });
  }

  function create(input: Args<"terminal.create">, agent?: AgentProgram) {
    if (busy()) return;
    setAttemptedAgent(agent);
    setActivity(agent ? "launching" : "creating");
    void action.run(async (track) => {
      const created = await core.createTerminal(input, track);
      setChosen(created.id);
    });
  }

  function startRole(program: AgentProgram = "claude") {
    const project = projectId();
    const worktree = worktreeId();
    mutateRole(
      "agent.start",
      {
        project_id: project,
        role: {
          key: "agent",
          title: program === "codex" ? agents.codex.title : text.role.title,
        },
        client: agents[program].client,
        cwd: worktree
          ? { kind: "worktree", worktree_id: worktree }
          : { kind: "project" },
      },
      program === "codex"
        ? {
            program,
            request: agentLaunchRequest(program, project, worktree || null),
          }
        : undefined,
    );
  }

  function close() {
    const current = terminal();
    if (!current || busy()) return;
    setAttemptedAgent(undefined);
    setActivity("closing");
    void action.run((track) => core.closeTerminal(current, track));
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
    activity,
    attemptedAgent,
    busy,
    client,
    terminal,
    terminals,
    roleAvailable,
    roleTab,
    mutateRole,
    startRole,
    worktrees,
    worktreeId,
    setWorktree,
    setChosen,
    close,
    respawn,
    createShell: () =>
      create({ cwd: { kind: "project", project_id: projectId() } }),
    launch: (program: AgentProgram) => {
      if (program === "codex" && roleAvailable() && !roleTab()) {
        startRole(program);
      } else {
        create(
          agentLaunchRequest(program, projectId(), worktreeId() || null),
          program,
        );
      }
    },
  };
}

export type ProjectTerminalActions = ReturnType<typeof createProjectTerminals>;

export interface TerminalCommands {
  available(): boolean;
  launch(program: AgentProgram): void;
}

/** What the one «Запустить» starts: an agent program, or the project's role. */
type LaunchChoice = AgentProgram | "role";

/**
 * «⋯» beside the launch: where the agent starts (ADE-73: the launch's
 * settings stay out of the way).
 */
function LaunchOptions(props: {
  controls: ProjectTerminalActions;
  busy: boolean;
}) {
  const [open, setOpen] = createSignal(false);
  const panelId = createUniqueId();
  const checkout = createUniqueId();
  let box: HTMLDivElement | undefined;
  let toggle: HTMLButtonElement | undefined;
  createEffect(open, (shown) => {
    if (!shown) return;
    const away = (event: PointerEvent) => {
      if (!(event.target instanceof Node) || !box?.contains(event.target))
        setOpen(false);
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  });
  return (
    <div
      class="terminal-more"
      ref={(element) => (box = element)}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || !open() || event.defaultPrevented) return;
        setOpen(false);
        toggle?.focus();
      }}
    >
      <button
        type="button"
        class="icon-button terminal-more-button"
        ref={(element) => (toggle = element)}
        aria-label={text.launchOptions}
        aria-expanded={open() ? "true" : "false"}
        aria-controls={panelId}
        onClick={() => setOpen(!open())}
      >
        <MoreIcon />
      </button>
      <div
        id={panelId}
        class="terminal-more-panel"
        role="group"
        aria-label={text.launchOptions}
        hidden={!open()}
      >
        <label for={checkout}>{text.checkout}</label>
        <Dropdown
          id={checkout}
          class="terminal-checkout"
          label={text.checkout}
          value={props.controls.worktreeId()}
          disabled={props.busy}
          options={[
            { value: "", label: text.mainCheckout },
            ...props.controls.worktrees().map((worktree) => ({
              value: worktree.id,
              label: worktree.path,
            })),
          ]}
          onChange={(value) => props.controls.setWorktree(value)}
        />
      </div>
    </div>
  );
}

export function ProjectTerminals(props: {
  controls: ProjectTerminalActions;
  open: boolean;
  sandbox?: true;
}) {
  const heading = createUniqueId();
  const panelId = createUniqueId();
  const accountsId = createUniqueId();
  const tabId = (terminalId: string) => `${panelId}-${terminalId}`;
  // The project keeps the user's choices while the terminal stream is closed.
  const detachedTerminals = new Set<string>();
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

  // ADE-73: one launch control, the client with its account in a dropdown
  // and one «Запустить»; the account lines stay as its description.
  const roleOffered = () =>
    props.controls.roleAvailable() && !props.controls.roleTab();
  const [chosen, setChosen] = createSignal<LaunchChoice>("claude");
  const choice = (): LaunchChoice =>
    chosen() === "role" && !roleOffered() ? "claude" : chosen();
  const program = (): AgentProgram | null =>
    choice() === "role" ? null : (choice() as AgentProgram);
  const programOption = (each: AgentProgram): DropdownOption<LaunchChoice> => {
    const client = agents[each].client;
    const name = strings.accounts.clients[client];
    const start = starts
      .starts()
      ?.find((entry) => entry.client === client)?.start;
    return {
      value: each,
      label: start?.kind === "account" ? `${name} · ${start.label}` : name,
      hint: !start
        ? undefined
        : start.kind === "account"
          ? strings.accounts.start.resolvedBy[start.by]
          : startHint(client, start),
      icon: () => <ClientMark client={client} />,
    };
  };
  const launchOptions = (): DropdownOption<LaunchChoice>[] => [
    ...agentPrograms.map(programOption),
    ...(roleOffered()
      ? [
          {
            value: "role" as const,
            label: text.role.option,
            hint: text.role.optionHint,
            icon: () => <ClientMark client="claude_code" />,
          },
        ]
      : []),
  ];
  const blocked = () => {
    const current = program();
    return current !== null && launchBlocked(current);
  };
  /** The button reads «Запустить»; its name says what it starts. */
  const launchName = () => {
    const current = program();
    return current
      ? strings.shell.palette.actions[agents[current].command]
      : text.role.start;
  };
  const launch = () => {
    const current = program();
    if (current) props.controls.launch(current);
    else props.controls.startRole();
  };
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

  return (
    <section class="project-terminals" aria-labelledby={heading}>
      <h4 id={heading} tabindex="-1">
        {text.projectTitle}
      </h4>
      <Show when={!props.sandbox}>
        <div class="terminals-bar">
          <div class="terminal-launch">
            <Dropdown
              class="terminal-launch-choice"
              label={text.launchWhat}
              value={choice()}
              disabled={busy()}
              options={launchOptions()}
              onChange={setChosen}
            />
            <button
              type="button"
              class="primary"
              aria-label={launchName()}
              disabled={busy() || blocked()}
              aria-describedby={(() => {
                const current = program();
                return current && blocked()
                  ? lineId(agents[current].client)
                  : undefined;
              })()}
              onClick={launch}
            >
              <PlayIcon />
              {text.launch}
            </button>
          </div>
          <button
            type="button"
            class="quiet terminal-new"
            disabled={busy()}
            onClick={props.controls.createShell}
          >
            <PlusIcon />
            {text.create}
          </button>
          <LaunchOptions controls={props.controls} busy={busy()} />
        </div>
        <Show when={props.controls.accounts()}>
          <div class="visually-hidden">
            <StartAccounts starts={starts.starts()} lineId={lineId} />
          </div>
          <StartOffers starts={starts.starts()} />
        </Show>
      </Show>
      <Progress action={action} what={text[props.controls.activity()]} />
      <Show when={action.error()}>
        {(error) => (
          <Show
            when={launchError()}
            fallback={<ErrorMessage error={error()} />}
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
          <Show when={terminal()}>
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
                        </span>
                      </button>
                    );
                  }}
                </For>
              </div>
              <div class="terminal-tab-actions">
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
        aria-describedby={terminal() ? accountsId : undefined}
      >
        <Show when={terminal()?.agent && terminal()}>
          {(current) => (
            <RoleTabHeader
              terminal={current()}
              controls={props.controls}
              sandbox={props.sandbox}
            />
          )}
        </Show>
        {/* The tab's accounts: read with the tab, no line of their own. */}
        <div id={accountsId} class="visually-hidden">
          <Show when={props.controls.accounts()} keyed>
            {(accounts) => (
              <Show when={terminal()}>
                {(current) => (
                  <TabAccounts actions={accounts} terminal={current()} />
                )}
              </Show>
            )}
          </Show>
        </div>
        <Show when={props.open && client()} keyed>
          {(connected) => (
            <Show when={view()}>
              {(current) => (
                <TerminalView
                  client={connected}
                  terminalId={current().id}
                  generation={current().generation}
                  agent={current().agent}
                  label={text.screen}
                  ended={
                    Boolean(endedAgent()) ||
                    terminal()?.state === "lost" ||
                    terminal()?.state === "exited"
                  }
                  initiallyDetached={detachedTerminals.has(current().id)}
                  onDetachChange={(detached) => {
                    if (detached) detachedTerminals.add(current().id);
                    else detachedTerminals.delete(current().id);
                  }}
                />
              )}
            </Show>
          )}
        </Show>
      </div>
    </section>
  );
}
