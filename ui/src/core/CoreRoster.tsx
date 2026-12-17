// «Агенты» on the real source: the project's live roles from the core, the
// same terminals the role tabs in «Терминалы» read, and the roles that wait
// for their first start (`role.list`, projects.md 5) with «Запустить» and
// «Убрать». The table is the roster's (ADE-73); what a team adds (new
// members, shares, task links) waits for S3.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
} from "solid-js";
import { ClientName } from "../clients/ClientMark";
import { modelIdAttributes } from "../clients/model-name";
import { clientModel } from "../team/session";
import type {
  Common_AdapterRole,
  Common_ControlRole,
  Common_Terminal,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { AgentRowName, agentShort } from "../team/parts";
import { ChevronRight } from "../team/icons";
import { ErrorMessage } from "./parts";
import {
  RoleControlLine,
  unverifiedLaunch,
  useRoleControl,
} from "./RoleControl";
import { roleStateLabel, UnreadMail } from "./RoleTabHeader";
import type { ProjectTerminalActions } from "./ProjectTerminals";

const text = strings.team;
const role = strings.terminal.role;

/** The roster's short client names, as the team's table has them. */
const teamClient = {
  claude_code: "claude",
  codex: "codex",
  qwen_code: "qwen",
  antigravity: "antigravity",
} as const;

type Tone = "ok" | "warn" | "danger" | "muted";

export function rosterTone(terminal: Common_Terminal): Tone {
  if (terminal.state === "lost") return "danger";
  switch (terminal.agent?.state) {
    case "running":
      return "ok";
    case "starting":
    case "waiting_approval":
    case "at_limit":
      return "warn";
    default:
      return "muted";
  }
}

export function rosterModel(
  roleInfo: Pick<Common_AdapterRole, "client" | "model">,
) {
  if (roleInfo.client === "open_code2") return roleInfo.model ?? role.default;
  return clientModel({
    client: teamClient[roleInfo.client],
    model: roleInfo.model ?? role.default,
  });
}

function folder(path: string): string {
  return (
    path
      .split(/[\\/]+/)
      .filter(Boolean)
      .at(-1) ?? path
  );
}

function rosterTitle(title: string, control: Common_ControlRole | undefined) {
  if (control?.set === "pm" && (title === "PM" || title === "ПМ"))
    return strings.control.sets.pm;
  return title;
}

export function createRoleAccount(
  controls: ProjectTerminalActions,
  terminal: () => Common_Terminal | undefined,
) {
  const bound = () =>
    terminal()?.accounts?.find(
      (binding) => binding.client === terminal()?.agent?.client,
    )?.account_id;
  // The label the registry gives now. On a disconnect the accounts go away
  // for a moment while the terminal keeps its binding: the row then keeps the
  // last label it showed for that binding, and says the label is unknown
  // (never «нет аккаунта») when it has none to keep.
  let last: { id: string; label: string } | undefined;
  const account = createMemo(() => {
    const id = bound();
    if (!id) return undefined;
    const label = controls
      .accounts()
      ?.list()
      .find((item) => item.id === id)?.label;
    if (label) last = { id, label };
    return label ?? (last?.id === id ? last.label : role.unknown);
  });
  return { bound, account };
}

function RoleRow(props: {
  controls: ProjectTerminalActions;
  terminal: Common_Terminal;
  onOpen: (terminalId: string) => void;
}) {
  const nameId = createUniqueId();
  const detailsId = createUniqueId();
  const controlId = createUniqueId();
  const modelId = createUniqueId();
  const agent = () => props.terminal.agent!;
  const control = useRoleControl(() => agent().role_id);
  const title = () => rosterTitle(props.terminal.title, control());
  const { bound, account } = createRoleAccount(
    props.controls,
    () => props.terminal,
  );
  return (
    <button
      type="button"
      class="agent-row"
      data-opener={`roster:${props.terminal.id}`}
      data-state={agent().state}
      aria-labelledby={nameId}
      aria-describedby={`${controlId} ${detailsId}${agent().model ? ` ${modelId}` : ""}`}
      onClick={() => props.onOpen(props.terminal.id)}
    >
      <span
        class="agent-mark"
        data-tone={rosterTone(props.terminal)}
        aria-hidden="true"
      >
        {agentShort(title())}
      </span>
      <span class="agent-row-identity">
        <AgentRowName id={nameId} name={title()}>
          <UnreadMail shown={props.terminal.unread_mail} />
        </AgentRowName>
        <Show when={control()}>
          {(current) => <RoleControlLine control={current()} id={controlId} />}
        </Show>
      </span>
      <span id={detailsId} class="agent-row-details">
        <span class="agent-row-model" {...modelIdAttributes(agent().model)}>
          <ClientName client={agent().client}>
            {rosterModel(agent())}
          </ClientName>
        </span>
        <span
          class="agent-row-account"
          data-missing={bound() ? undefined : ""}
          translate="no"
          title={account() ?? text.noAccount}
        >
          {account() ?? text.noAccount}
        </span>
        <span class="agent-row-state">
          <span class="agent-state" data-tone={rosterTone(props.terminal)}>
            <span class="state-dot" aria-hidden="true" />
            <span>{roleStateLabel(props.terminal)}</span>
          </span>
        </span>
        <span class="agent-row-task" translate="no" title={props.terminal.cwd}>
          {folder(props.terminal.cwd)}
        </span>
      </span>
      <span class="agent-row-open">
        <ChevronRight />
      </span>
      <Show when={agent().model}>
        {(model) => (
          <span id={modelId} hidden>
            {model()}
          </span>
        )}
      </Show>
    </button>
  );
}

function RosterLaunch(props: {
  roleId: string;
  terminal: Common_Terminal;
  onScreen: (terminalId: string) => void;
}) {
  const control = useRoleControl(() => props.roleId);
  const words = strings.control.role;
  return (
    <Show when={unverifiedLaunch(control(), props.terminal.generation)}>
      <div class="roster-launch" data-launch="unverified">
        <span class="agent-row-launch" role="status">
          {words.unverified}
        </span>
        <button
          type="button"
          aria-label={words.openTabLabel(props.terminal.title)}
          onClick={() => props.onScreen(props.terminal.id)}
        >
          {words.openTab}
        </button>
      </div>
    </Show>
  );
}

/**
 * Starts a role that never started, as its row's «Запустить» does; the
 * controls refuse while one of the project's operations runs.
 */
export function startWaitingRole(
  controls: ProjectTerminalActions,
  role: Common_AdapterRole,
) {
  controls.mutateRole("agent.start", {
    project_id: controls.projectId(),
    role: { key: role.key, title: role.title },
    client: role.client,
    cwd: { kind: "project" },
    ...(role.model ? { model: role.model } : {}),
    ...(role.effort ? { effort: role.effort } : {}),
  });
}

/** A role that never started: no tab yet, started or removed from its row. */
function WaitingRow(props: {
  controls: ProjectTerminalActions;
  role: Common_AdapterRole;
}) {
  const nameId = createUniqueId();
  const modelId = createUniqueId();
  const live = text.roster.live;
  const control = useRoleControl(() => props.role.id);
  const title = () => rosterTitle(props.role.title, control());
  const start = () => startWaitingRole(props.controls, props.role);
  return (
    <div
      class="agent-row agent-row-waiting"
      data-state="never_started"
      data-role-key={props.role.key}
      role="group"
      aria-labelledby={nameId}
      aria-describedby={props.role.model ? modelId : undefined}
    >
      <span class="agent-mark" data-tone="muted" aria-hidden="true">
        {agentShort(title())}
      </span>
      <span class="agent-row-identity">
        <AgentRowName id={nameId} name={title()} />
        <Show when={control()}>
          {(current) => <RoleControlLine control={current()} />}
        </Show>
      </span>
      <span class="agent-row-details">
        <span class="agent-row-model" {...modelIdAttributes(props.role.model)}>
          <ClientName client={props.role.client}>
            {rosterModel(props.role)}
          </ClientName>
        </span>
        <span class="agent-row-account" title={live.accountAtLaunch}>
          {live.accountAtLaunch}
        </span>
        <span class="agent-row-state">
          <span class="agent-state" data-tone="muted">
            <span class="state-dot" aria-hidden="true" />
            <span>{live.waiting}</span>
          </span>
        </span>
      </span>
      <span class="agent-row-actions">
        <button
          type="button"
          class="ov-button"
          disabled={props.controls.busy()}
          aria-label={live.start(title())}
          onClick={start}
        >
          {live.startShort}
        </button>
        <button
          type="button"
          class="ov-button"
          disabled={props.controls.busy()}
          aria-label={live.remove(title())}
          onClick={() =>
            props.controls.mutateRole("role.remove", {
              role_id: props.role.id,
            })
          }
        >
          {live.removeShort}
        </button>
      </span>
      <Show when={props.role.model}>
        {(model) => (
          <span id={modelId} hidden>
            {model()}
          </span>
        )}
      </Show>
    </div>
  );
}

/**
 * How the project's role list was read: not answered yet, answered, or
 * refused with the core's error (ADE-182 shows its reason and waits for it).
 */
export type CoreRoleRead =
  | { state: "pending" }
  | { state: "done" }
  | { state: "failed"; error: unknown };

/**
 * The project's roles that wait for their first start, read again whenever a
 * role tab comes or goes and after each role action.
 */
export function createCoreRoster(
  controls: ProjectTerminalActions,
  liveRoles: () => readonly Common_AdapterRole[] | null,
) {
  const [listed, setListed] = createSignal<readonly Common_AdapterRole[]>([]);
  const [read, setRead] = createSignal<CoreRoleRead>({ state: "pending" });
  const terminals = createMemo(() =>
    controls.terminals().filter((item) => item.agent),
  );
  const roles = () => liveRoles() ?? listed();
  const waiting = createMemo(() => {
    const started = new Set(terminals().map((item) => item.agent?.role_id));
    return roles().filter(
      (role) =>
        role.state === "never_started" &&
        !role.terminal_id &&
        role.removed_at === null &&
        !started.has(role.id),
    );
  });
  let asked = 0;
  createEffect(
    () => {
      const live = liveRoles();
      if (live !== null) return live;
      const connected = controls.client();
      if (!connected || !controls.roleAvailable() || controls.action.running())
        return null;
      const tabs = terminals()
        .map((item) => item.id)
        .join(",");
      return `${connected.welcome.core.instance_id}|${controls.projectId()}|${tabs}`;
    },
    (source) => {
      const turn = ++asked;
      if (typeof source !== "string") {
        if (source !== null) {
          setListed(source);
          setRead({ state: "done" });
        }
        return;
      }
      const connected = controls.client();
      if (!connected) return;
      connected
        .request("role.list", { project_id: controls.projectId() })
        .then(({ roles }) => {
          if (turn !== asked) return;
          setRead({ state: "done" });
          setListed(roles);
        })
        .catch((error: unknown) => {
          if (turn === asked) setRead({ state: "failed", error });
        });
    },
  );
  const pm = () =>
    roles().find(
      (role) =>
        role.removed_at === null && (role.control?.set ?? role.key) === "pm",
    );
  return {
    terminals,
    waiting,
    failed: () => liveRoles() === null && read().state === "failed",
    /** The role read; the core's own role list counts as read. */
    read: (): CoreRoleRead =>
      liveRoles() === null ? read() : { state: "done" },
    count: () => terminals().length + waiting().length,
    pm,
    pmTerminal: () => {
      const id = pm()?.id;
      return id
        ? terminals().find((terminal) => terminal.agent?.role_id === id)
        : undefined;
    },
  };
}

export type CoreProjectRoster = ReturnType<typeof createCoreRoster>;

/** A role's task from the journal (tasks.md 9.2), for its line in «Агенты». */
export interface RoleTask {
  key: string;
  title: string;
  /** The role ended its turn without returning it: local time. */
  ended: string | null;
  /** Other open tasks it holds, as a lead or PM does. */
  more: number;
}

/** Under a role's row: its task, and when it stopped without returning it. */
function RoleTaskLine(props: { task: RoleTask }) {
  return (
    <p class="roster-task" data-ended={props.task.ended ? "" : undefined}>
      <span class="roster-task-key" translate="no">
        {props.task.key}
      </span>{" "}
      <span class="roster-task-title" title={props.task.title}>
        {props.task.title}
      </span>
      <Show when={props.task.more > 0}>
        <span class="muted"> {text.roster.moreTasks(props.task.more)}</span>
      </Show>
      <Show when={props.task.ended}>
        {(at) => (
          <span class="roster-task-ended" role="status">
            {text.workerEnded} · {at()}
          </span>
        )}
      </Show>
    </p>
  );
}

export function CoreRoster(props: {
  controls: ProjectTerminalActions;
  roster: CoreProjectRoster;
  /** Brings the role's terminal into view. */
  onOpen: (terminalId: string) => void;
  /** The task a role holds, from the task journal; none without it. */
  taskOf?: (roleId: string) => RoleTask | null;
}) {
  const titleId = createUniqueId();
  const columns = text.roster.columns;
  const { terminals, waiting, failed, count } = props.roster;
  return (
    <section class="team-section" aria-labelledby={titleId}>
      <div class="team-section-head">
        <h3 id={titleId} tabindex="-1" data-view-title>
          {text.roster.title}
        </h3>
        <span class="count">{strings.number(count())}</span>
      </div>
      <Show when={failed()}>
        <p class="muted" role="status">
          {text.roster.live.failed}
        </p>
      </Show>
      <Show
        when={count() > 0}
        fallback={
          <div class="region-empty">
            <p class="empty-title">{text.roster.live.empty}</p>
            <p class="muted">{text.roster.live.emptyText}</p>
          </div>
        }
      >
        <div class="roster-table" data-live="">
          <div class="roster-columns" aria-hidden="true">
            <span class="roster-column-name">{columns.agent}</span>
            <span>{columns.model}</span>
            <span>{columns.account}</span>
            <span>{columns.state}</span>
            <span>{text.roster.live.folder}</span>
          </div>
          <ul class="roster" aria-label={text.roster.title}>
            <For each={terminals()} keyed={(item) => item.id}>
              {(item) => (
                <li class="roster-item">
                  <RoleRow
                    controls={props.controls}
                    terminal={item()}
                    onOpen={props.onOpen}
                  />
                  <RosterLaunch
                    roleId={item().agent?.role_id ?? ""}
                    terminal={item()}
                    onScreen={(terminalId) => {
                      props.controls.setRoleView("terminal");
                      props.onOpen(terminalId);
                    }}
                  />
                  <Show
                    when={props.taskOf?.(item().agent?.role_id ?? "") ?? null}
                  >
                    {(task) => <RoleTaskLine task={task()} />}
                  </Show>
                </li>
              )}
            </For>
            <For each={waiting()} keyed={(item) => item.id}>
              {(item) => (
                <li class="roster-item">
                  <WaitingRow controls={props.controls} role={item()} />
                </li>
              )}
            </For>
          </ul>
        </div>
      </Show>
      <Show when={waiting().length > 0 && props.controls.action.error()}>
        {(error) => <ErrorMessage error={error()} />}
      </Show>
    </section>
  );
}
