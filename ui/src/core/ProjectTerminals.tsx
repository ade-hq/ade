import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  lazy,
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

export function ProjectTerminals(props: {
  controls: ProjectTerminalActions;
  open: boolean;
  sandbox?: true;
}) {
  const heading = createUniqueId();
  const checkout = createUniqueId();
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

  return (
    <section class="project-terminals" aria-labelledby={heading}>
      <h4 id={heading} tabindex="-1">
        {text.projectTitle}
      </h4>
      <Show when={!props.sandbox}>
        <div class="project-terminal-actions">
          <button
            type="button"
            class="primary"
            disabled={busy()}
            onClick={props.controls.createShell}
          >
            {text.create}
          </button>
        </div>
        <div class="project-agent-launch">
          <div class="project-terminal-actions">
            <label for={checkout}>{text.checkout}</label>
            <select
              id={checkout}
              disabled={busy()}
              onChange={(event) =>
                props.controls.setWorktree(event.currentTarget.value)
              }
            >
              <option value="" selected={!props.controls.worktreeId()}>
                {text.mainCheckout}
              </option>
              <For each={props.controls.worktrees()}>
                {(worktree) => (
                  <option
                    value={worktree.id}
                    selected={worktree.id === props.controls.worktreeId()}
                  >
                    {worktree.path}
                  </option>
                )}
              </For>
            </select>
          </div>
          <div class="project-terminal-actions">
            <For each={agentPrograms}>
              {(program) => (
                <button
                  type="button"
                  class="quiet"
                  disabled={busy() || launchBlocked(program)}
                  aria-describedby={
                    launchBlocked(program)
                      ? lineId(agents[program].client)
                      : undefined
                  }
                  onClick={() => props.controls.launch(program)}
                >
                  <ClientMark client={agents[program].client} />
                  {strings.shell.palette.actions[agents[program].command]}
                </button>
              )}
            </For>
            <Show
              when={props.controls.roleAvailable() && !props.controls.roleTab()}
            >
              <button
                type="button"
                class="quiet"
                disabled={busy()}
                onClick={() => props.controls.startRole()}
              >
                {text.role.start}
              </button>
            </Show>
          </div>
          <Show when={props.controls.accounts()}>
            <StartAccounts starts={starts.starts()} lineId={lineId} />
            <StartOffers starts={starts.starts()} />
          </Show>
        </div>
      </Show>
      <Show
        when={props.sandbox}
        fallback={
          <div class="project-terminal-actions">
            <Show when={terminal()}>
              <select
                aria-label={text.select}
                onChange={(event) =>
                  props.controls.setChosen(event.currentTarget.value)
                }
              >
                <For each={terminals()}>
                  {(item) => (
                    <option
                      value={item.id}
                      selected={item.id === terminal()?.id}
                    >
                      {text.option(item.title, item.position)}
                    </option>
                  )}
                </For>
              </select>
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
            </Show>
          </div>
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
      <Show when={terminal()?.agent && terminal()}>
        {(current) => (
          <RoleTabHeader
            terminal={current()}
            controls={props.controls}
            sandbox={props.sandbox}
          />
        )}
      </Show>
      <Show when={props.controls.accounts()} keyed>
        {(accounts) => (
          <Show when={terminal()}>
            {(current) => (
              <TabAccounts actions={accounts} terminal={current()} />
            )}
          </Show>
        )}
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
    </section>
  );
}
