import { RefusedStartRows } from "../core/RefusedStartRows";
// ADE-182: «Агенты» in the rail, the roles of every project in one roster,
// grouped by project (ADE-1b, «Команды»). Each group reads its project
// through the pieces the project's own «Агенты» reads: the team session for
// the demo's agents and for every role's task (`project-team.ts`), and with
// a core the role tabs and the roles that wait for their first start
// (`CoreRoster.tsx`). A row opens the project's «Агенты» on its role
// (`roster-target.ts`). Projects without roles follow with their launch
// actions. A project whose roles cannot be read says why in its own place.
import { shownRoleTitle } from "./role-titles";
import {
  Errored,
  For,
  Loading,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  useContext,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { ChargeNoticeScope } from "../accounts/ChargeNoticeScope";
import { ClientName } from "../clients/ClientMark";
import { teamClientIcon, type ClientIconId } from "../clients/marks";
import { modelIdAttributes } from "../clients/model-name";
import {
  createCoreRoster,
  createRoleAccount,
  rosterTone,
  type RoleTask,
} from "../core/CoreRoster";
import { describeError } from "../core/errors";
import { handedIn, handedInRound } from "../core/handed-in";
import { HookStatusChip } from "../core/HookStatusLine";
import { useRoleRecovery } from "../core/RoleControl";
import { comesBack } from "../core/comes-back";
import {
  createProjectTerminals,
  type ProjectTerminalActions,
} from "../core/ProjectTerminals";
import { DeafMark } from "../core/DeafMark";
import { roleStateLabel } from "../core/RoleTabHeader";
import { globalRosterModel, roleModel } from "../core/roster-model";
import { createWaitingLaunch } from "../core/waiting-launch";
import {
  ProjectsSourceContext,
  singleAgentMode,
  type CoreActions,
  type Project,
} from "../data/projects-source";
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../ipc/wire.generated";
import { createPress, type Hold } from "../shell/press";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { createMinuteClock } from "./stop";
import {
  ProjectWithoutRoles,
  RosterOperation,
  RowRefusal,
  RowStart,
  StandaloneAgents,
} from "./GlobalRosterActions";
import { ChevronRight } from "./icons";
import {
  AgentRowName,
  agentShort,
  agentStateText,
  agentTone,
  type Tone,
} from "./parts";
import { createProjectTeam, roleTask, type ProjectTeam } from "./project-team";
import { rosterTargetHref } from "./roster-target";
import { clientModel, type TeamSession } from "./session";
import type { Agent } from "./team-source";
import "./team.css";
import "./global-roster.css";

const text = strings.team;
const global = text.global;
const columns = text.roster.columns;

/**
 * A group's roles and hand-started terminals once the read settled.
 * Null roles indicate a failed read. An absent group is still reading.
 */
type ProjectRead = {
  roles: number | null;
  handCount?: number;
  hand?: () => readonly Common_Terminal[];
};
type Counts = ReadonlyMap<string, ProjectRead>;
type Report = (projectId: string, count: ProjectRead | undefined) => void;

/** One role's line: the roster's row, as a link to its project's «Агенты». */
function RosterRow(props: {
  href: string;
  /** The group's title, read with the role's name. */
  projectTitle: string;
  roleId: string;
  name: string;
  tone: Tone;
  /** None while nobody can say which client starts: `model` says so then. */
  client: ClientIconId | undefined;
  model: string;
  modelId: string | null;
  account: string;
  /** What a card says of the account: it has no column names. `alone`: of the model too. */
  onCard?: { line: string; alone: boolean };
  accountMissing: boolean;
  nextAccount?: { label: string; title: string };
  state: string;
  /** Under the state of an agent that handed its work in. */
  round?: string;
  progress?: { line: string; late?: string };
  task: RoleTask | null | undefined;
  /** What the agent does without a task: the demo's activity. */
  activity: string;
  /** The tab of a role that has one, for its hook status. */
  terminal?: Common_Terminal;
}) {
  const nameId = createUniqueId();
  const detailsId = createUniqueId();
  const modelId = createUniqueId();
  const more = () =>
    props.task && props.task.more > 0
      ? text.roster.moreTasks(props.task.more)
      : "";
  const taskText = () =>
    props.task
      ? [props.task.key, props.task.title, more()].filter(Boolean).join(" ")
      : props.activity;
  return (
    <a
      class="agent-row"
      href={props.href}
      data-role={props.roleId}
      data-live={props.terminal ? "" : undefined}
      aria-labelledby={`${nameId} ${props.projectTitle}`}
      aria-describedby={props.modelId ? `${detailsId} ${modelId}` : detailsId}
      onClick={(event) => followInApp(event, props.href)}
    >
      <span class="agent-mark" data-tone={props.tone} aria-hidden="true">
        {agentShort(props.name)}
      </span>
      <AgentRowName id={nameId} name={props.name}>
        <DeafMark
          shown={props.terminal?.deaf}
          terminal={props.terminal}
          task={props.task}
        />
        <Show when={props.terminal}>
          {(terminal) => (
            // This roster has no «Запуск не подтверждён» of its own.
            <HookStatusChip terminal={terminal()} launchNoticeShown={false} />
          )}
        </Show>
      </AgentRowName>
      <span id={detailsId} class="agent-row-details">
        <span
          class="agent-row-model"
          data-table-only={props.onCard?.alone ? "" : undefined}
          {...modelIdAttributes(props.modelId)}
        >
          <Show when={props.client} fallback={props.model}>
            {(client) => (
              <ClientName client={client()}>{props.model}</ClientName>
            )}
          </Show>
        </span>
        <span
          class="agent-row-account"
          data-missing={props.accountMissing ? "" : undefined}
          translate="no"
          title={props.onCard ? undefined : props.account}
        >
          <Show when={props.onCard} fallback={props.account}>
            {(card) => (
              <>
                <span data-card-only="" title={card().line}>
                  {card().line}
                </span>
                <span data-table-only="" title={props.account}>
                  {props.account}
                </span>
              </>
            )}
          </Show>
          <Show when={props.nextAccount}>
            {(line) => (
              <span class="global-roster-next-account" title={line().title}>
                {text.global.nextAccount(line().label)}
              </span>
            )}
          </Show>
        </span>
        <span
          class="agent-row-state"
          title={
            props.progress
              ? [props.progress.line, props.progress.late]
                  .filter(Boolean)
                  .join(" ")
              : props.state
          }
        >
          <Show
            when={props.progress}
            fallback={
              <>
                <span class="agent-state" data-tone={props.tone}>
                  <span class="state-dot" aria-hidden="true" />
                  <span>{props.state}</span>
                </span>
                <Show when={props.round}>
                  {(line) => <span class="agent-row-round">{line()}</span>}
                </Show>
              </>
            }
          >
            {(progress) => (
              <span class="core-progress" role="status">
                {progress().line}
                <Show when={progress().late}>
                  {(late) => <span class="core-progress-late"> {late()}</span>}
                </Show>
              </span>
            )}
          </Show>
        </span>
        <span class="agent-row-task" title={taskText() || undefined}>
          <Show
            when={props.task}
            fallback={
              // Never an empty cell: the row keeps its line and says so.
              props.activity || <span class="muted">{text.roster.noTask}</span>
            }
          >
            {(task) => (
              <>
                <span class="task-id" translate="no">
                  {task().key}
                </span>{" "}
                {task().title}
                <Show when={more()}>
                  <span class="muted"> {more()}</span>
                </Show>
              </>
            )}
          </Show>
        </span>
      </span>
      <span class="agent-row-open">
        <ChevronRight />
      </span>
      <Show when={props.modelId}>
        {(model) => (
          <span id={modelId} hidden>
            {model()}
          </span>
        )}
      </Show>
    </a>
  );
}

/** A project's heading and the table its rows go in. */
function Group(props: {
  project: Project;
  titleId: string;
  count: number;
  children: JSX.Element;
}) {
  return (
    <section
      class="team-section global-roster-group"
      aria-labelledby={props.titleId}
      data-project={props.project.key}
    >
      <div class="team-section-head">
        <h3 id={props.titleId} title={props.project.name}>
          {props.project.name}
        </h3>
        <span class="count">{strings.number(props.count)}</span>
      </div>
      <div class="roster-table">
        <div class="roster-columns" aria-hidden="true">
          <span class="roster-column-name">{columns.agent}</span>
          <span>{columns.model}</span>
          <span>{columns.account}</span>
          <span>{columns.state}</span>
          <span>{columns.task}</span>
        </div>
        <ul class="roster" aria-labelledby={props.titleId}>
          {props.children}
        </ul>
      </div>
    </section>
  );
}

/** The task the demo's agent works on, as its project's roster shows it. */
function demoTask(session: TeamSession | null, agent: Agent): RoleTask | null {
  const task = session?.task(agent.taskId);
  return task
    ? { key: task.id, title: task.title, ended: null, more: 0 }
    : null;
}

/** The demo's team: its agents, as the project's own «Агенты» lists them. */
function DemoGroup(props: {
  project: Project;
  session: TeamSession | null;
  href: (roleId: string) => string;
  report: Report;
}) {
  const titleId = createUniqueId();
  const agents = (): readonly Agent[] => props.session?.team.agents ?? [];
  createEffect(
    () => agents().length,
    (count) => props.report(props.project.id, { roles: count }),
  );
  return (
    <Show when={agents().length > 0}>
      <Group project={props.project} titleId={titleId} count={agents().length}>
        <For each={agents()}>
          {(agent) => {
            return (
              <li class="roster-item">
                <RosterRow
                  href={props.href(agent.id)}
                  projectTitle={titleId}
                  roleId={agent.id}
                  name={agent.name}
                  tone={agentTone[agent.state]}
                  client={teamClientIcon[agent.client]}
                  model={clientModel(agent)}
                  modelId={agent.model || null}
                  account={agent.account ?? text.noAccount}
                  accountMissing={agent.account === null}
                  state={agentStateText(agent)}
                  task={demoTask(props.session, agent)}
                  activity={agent.activity}
                />
              </li>
            );
          }}
        </For>
      </Group>
    </Show>
  );
}

/** A role tab of the core: its account, state and task as the roster has them. */
function CoreTabRow(props: {
  controls: ProjectTerminalActions;
  terminal: Common_Terminal;
  task: RoleTask | null | undefined;
  href: (roleId: string) => string;
  projectTitle: string;
  sandbox?: true;
  progressInState: boolean;
}) {
  const agent = () => props.terminal.agent!;
  const now = createMinuteClock(() => Boolean(props.terminal.background));
  const { bound, account } = createRoleAccount(
    props.controls,
    () => props.terminal,
  );
  const [nextAccount, setNextAccount] = createSignal<{
    label: string;
    title: string;
  }>();
  const recovery = useRoleRecovery(() => agent().role_id);
  const local = () => Boolean(props.controls.savedModel(agent().role_id).local);
  const back = () => comesBack(props.terminal, recovery())?.kind;
  const canStart = () =>
    (props.terminal.state === "lost" || props.terminal.state === "exited") &&
    back() !== "waiting" &&
    back() !== "starting" &&
    props.controls.roleAvailable();
  const model = createMemo(() =>
    globalRosterModel(agent(), props.terminal.state === "running"),
  );
  const managed = () => props.controls.managedLaunchFor(props.terminal);
  const refused = () => {
    const launch = managed();
    return (
      (launch && launch.state !== "preparing") ||
      props.controls.roleRefusal("agent.relaunch", agent().role_id)
    );
  };
  const round = () => {
    const hand = refused() ? undefined : handedIn(props.terminal, recovery());
    return hand && handedInRound(hand);
  };
  const progress = () => {
    const controls = props.controls;
    if (!props.progressInState) return undefined;
    const launch = managed();
    const composer = strings.terminal.dialogue.composer;
    const line =
      launch?.state === "preparing"
        ? launch.instead
          ? composer.downloading
          : composer.preparing
        : strings.core.working(
            strings.terminal[controls.activity()].replace(/…$/, ""),
            controls.action.phase(),
          );
    return {
      line,
      late:
        launch?.state === "preparing" && launch.instead
          ? undefined
          : controls.startLate(),
    };
  };
  return (
    <>
      <RosterRow
        href={props.href(agent().role_id)}
        projectTitle={props.projectTitle}
        roleId={agent().role_id}
        name={props.terminal.title}
        tone={refused() ? "danger" : rosterTone(props.terminal, recovery())}
        client={agent().client}
        model={model().label}
        modelId={model().id}
        account={
          local()
            ? strings.terminal.single.local.source
            : (account() ?? text.noAccount)
        }
        accountMissing={!local() && !bound()}
        nextAccount={nextAccount()}
        state={
          refused()
            ? strings.projectRun.startFailed
            : roleStateLabel(props.terminal, recovery(), now())
        }
        round={round()}
        progress={progress()}
        terminal={props.terminal}
        task={props.task}
        activity=""
      />
      <Show when={canStart()}>
        <RowStart
          terminal={props.terminal}
          controls={props.controls}
          sandbox={props.sandbox}
          accountId={bound()}
          onNextAccount={setNextAccount}
        />
      </Show>
      <RefusedStartRows
        controls={props.controls}
        lines={props.terminal.refused_starts}
        running={props.terminal.state === "running"}
        href={props.href(agent().role_id)}
      />
      <RowRefusal
        controls={props.controls}
        terminal={props.terminal}
        progressInState={props.progressInState}
      />
    </>
  );
}

/** A role of the core that waits for its first start. */
function CoreWaitingRow(props: {
  controls: ProjectTerminalActions;
  hold: Hold;
  role: Common_AdapterRole;
  task: RoleTask | null | undefined;
  href: (roleId: string) => string;
  projectTitle: string;
}) {
  const live = text.roster.live;
  // The client and the model of the role's row in its project's list.
  const launch = createWaitingLaunch(
    props.controls,
    () => props.role,
    props.hold,
  );
  const words = strings.core.launchAccount;
  // Why a chosen account cannot start now is said in the project's own list.
  const account = () =>
    props.role.local
      ? strings.terminal.single.local.source
      : (launch.chosenAccount() ??
        (launch.accountByPlan() ? words.planPicks : live.accountAtLaunch));
  const onCard = () => {
    const alone = !launch.pair();
    if (launch.accountByPlan())
      return {
        line: alone ? words.planPicksAll : words.planPicksAccount,
        alone,
      };
    // The model's cell says the same words, and once is enough.
    return alone ? { line: live.accountAtLaunch, alone } : undefined;
  };
  return (
    <>
      <RosterRow
        href={props.href(props.role.id)}
        projectTitle={props.projectTitle}
        roleId={props.role.id}
        name={shownRoleTitle(props.role)}
        tone="muted"
        client={launch.pair()?.client}
        model={launch.model()}
        modelId={roleModel(launch.pair()) ?? null}
        account={account()}
        onCard={onCard()}
        accountMissing={false}
        state={live.waiting}
        task={props.task}
        activity=""
      />
      <RefusedStartRows
        controls={props.controls}
        lines={props.role.refused_starts}
      />
    </>
  );
}

/** The core's roles of a project: its role tabs, then the roles not started. */
function CoreGroup(props: {
  core: CoreActions;
  project: Project;
  team: ProjectTeam;
  hold: Hold;
  href: (roleId: string) => string;
  report: Report;
}) {
  const titleId = createUniqueId();
  const projectId = props.project.id;
  const controls = createProjectTerminals(props.core, () => projectId);
  const runningRelaunch = () => {
    const launch = controls.attemptedLaunch();
    return launch?.op === "agent.relaunch" && controls.action.running()
      ? launch
      : undefined;
  };
  // Keep one place for progress throughout a launch that checks charges or asks
  // about the limit, including after the check or question clears.
  const chargeFlow = createMemo<ReturnType<typeof runningRelaunch>>(
    (previous) => {
      const launch = runningRelaunch();
      return previous === launch ||
        controls.checkingCharges() ||
        controls.awaitingFullLimit()
        ? launch
        : undefined;
    },
  );
  const progressRole = createMemo(() => {
    const launch = runningRelaunch();
    if (!launch || launch === chargeFlow()) return undefined;
    const id = launch.args.role_id;
    return controls.terminals().some(({ agent }) => agent?.role_id === id)
      ? id
      : undefined;
  });
  const roster = createCoreRoster(
    controls,
    () => props.core.liveRoles?.(projectId) ?? null,
  );
  const roleCount = createMemo(roster.count);
  const taskOf = (roleId: string) => roleTask(props.team.settled(), roleId);
  const single = () => singleAgentMode(props.project, true);
  const hand = createMemo(() =>
    controls
      .terminals()
      .filter(
        (terminal) =>
          terminal.state === "running" &&
          !terminal.agent &&
          terminal.hand_session?.client,
      ),
  );
  const handCount = createMemo(() => hand().length);
  const failure = () => {
    const read = roster.read();
    return read.state === "failed" ? read : null;
  };
  // Counted once the role list has answered; a core without role control
  // has its role tabs only, and those come with the connection.
  const settled = () =>
    roster.read().state !== "pending" ||
    (Boolean(controls.client()) && !controls.roleAvailable());
  createEffect(
    () =>
      failure()
        ? { roles: null }
        : settled()
          ? { roles: roleCount(), handCount: handCount(), hand }
          : undefined,
    (count) => props.report(projectId, count),
  );
  return (
    <Show
      when={failure()}
      fallback={
        <Show when={roster.count() > 0}>
          <Group
            project={props.project}
            titleId={titleId}
            count={roster.count()}
          >
            <For each={roster.terminals()} keyed={(item) => item.id}>
              {(item) => (
                <li class="roster-item">
                  <CoreTabRow
                    controls={controls}
                    terminal={item()}
                    task={taskOf(item().agent?.role_id ?? "")}
                    href={props.href}
                    projectTitle={titleId}
                    sandbox={props.project.sandbox}
                    progressInState={progressRole() === item().agent?.role_id}
                  />
                </li>
              )}
            </For>
            <For each={roster.waiting()} keyed={(item) => item.id}>
              {(item) => (
                <li class="roster-item">
                  <CoreWaitingRow
                    controls={controls}
                    hold={props.hold}
                    role={item()}
                    task={taskOf(item().id)}
                    href={props.href}
                    projectTitle={titleId}
                  />
                </li>
              )}
            </For>
            <Show when={hand().length}>
              <li class="roster-item global-roster-standalone-item">
                <StandaloneAgents
                  controls={controls}
                  terminals={hand()}
                  single={single()}
                  canAdopt={controls.roleAvailable() && !single()}
                />
              </li>
            </Show>
          </Group>
          <RosterOperation
            controls={controls}
            progressInState={progressRole() !== undefined}
          />
        </Show>
      }
    >
      {(read) => (
        <Failed
          project={props.project}
          error={read().error}
          report={props.report}
        />
      )}
    </Show>
  );
}

/**
 * A project whose roles could not be read: one line with the reason the core
 * gave, its code and own words on hover.
 */
function Failed(props: {
  project: Project;
  error: unknown;
  report: Report;
  onRetry?: () => void;
}) {
  const reason = () => describeError(props.error);
  createEffect(
    () => props.project.id,
    (id) => props.report(id, { roles: null }),
  );
  return (
    <p
      class="global-roster-failed"
      role="status"
      data-project={props.project.key}
    >
      <span class="global-roster-failed-name" title={props.project.name}>
        {props.project.name}
      </span>
      <span
        class="global-roster-failed-reason"
        title={reason().detail ?? undefined}
      >
        {global.failed}: {reason().text}
      </span>
      <Show when={props.onRetry}>
        {(retry) => (
          <button type="button" class="ov-button" onClick={() => retry()()}>
            {global.retry}
          </button>
        )}
      </Show>
    </p>
  );
}

/** One project's roles, read as its own page reads them. */
function ProjectGroup(props: { project: Project; hold: Hold; report: Report }) {
  const core = useContext(ProjectsSourceContext).core;
  const project = props.project;
  // A live session this page starts ends with the page (project-team.ts).
  const team = createProjectTeam(() => project.id, true);
  const href = (roleId: string) =>
    rosterTargetHref(
      project.id,
      roleId,
      singleAgentMode(props.project, Boolean(core)),
    );
  // Gone from the list: it no longer counts.
  onCleanup(() => props.report(project.id, undefined));
  if (core)
    return (
      <CoreGroup
        core={core}
        project={props.project}
        team={team}
        hold={props.hold}
        href={href}
        report={props.report}
      />
    );
  return (
    <Loading fallback={null}>
      <DemoGroup
        project={project}
        session={team.session()}
        href={href}
        report={props.report}
      />
    </Loading>
  );
}

export function GlobalRoster() {
  const source = useContext(ProjectsSourceContext);
  // A row that changes above the pressed one would move it from under the finger.
  const press = createPress();
  const projects = createMemo(() => source.listProjects());
  const [counts, setCounts] = createSignal<Counts>(new Map());
  const report: Report = (projectId, count) =>
    setCounts((known) => {
      const previous = known.get(projectId);
      if (
        previous?.roles === count?.roles &&
        previous?.handCount === count?.handCount &&
        previous?.hand === count?.hand
      )
        return known;
      const next = new Map(known);
      if (count === undefined) next.delete(projectId);
      else next.set(projectId, count);
      return next;
    });
  const known = (project: Project) => counts().get(project.id);
  const teamless = () =>
    projects().filter((project) => known(project)?.roles === 0);
  const isSingle = (project: Project) =>
    singleAgentMode(project, Boolean(source.core));
  const includesSingle = () => teamless().some(isSingle);
  const total = () =>
    projects().reduce((sum, project) => sum + (known(project)?.roles ?? 0), 0);
  const handTotals = createMemo(() => {
    let single = 0;
    let team = 0;
    for (const project of projects()) {
      const count = known(project)?.handCount ?? 0;
      if (isSingle(project)) single += count;
      else team += count;
    }
    return { single, team };
  });
  const handTotal = () => handTotals().single + handTotals().team;
  const withRoles = () =>
    projects().filter((project) => (known(project)?.roles ?? 0) > 0).length;
  // Every project's read has settled, failed ones included.
  const settled = () => projects().every((project) => counts().has(project.id));
  // No project has a role: every one of them said so once read.
  const empty = () =>
    settled() &&
    handTotal() === 0 &&
    projects().every((project) => known(project)?.roles === 0);

  const content = () => (
    <div class="global-roster" onPointerDown={press.begin}>
      <Loading
        fallback={
          <p class="muted" role="status">
            {global.loading}
          </p>
        }
      >
        <Show when={empty()}>
          <div class="region-empty global-roster-empty">
            <p class="empty-title">
              {includesSingle() ? global.agentsNotStarted : global.empty}
            </p>
            <p class="muted">{global.emptyText}</p>
          </div>
        </Show>
        <Show when={total() > 0 || handTotal() > 0}>
          <p class="muted global-roster-summary">
            {[
              total() > 0 && global.summary(total(), withRoles()),
              handTotals().single > 0 &&
                global.handSummary(handTotals().single, true),
              handTotals().team > 0 && global.handSummary(handTotals().team),
            ]
              .filter(Boolean)
              .join(" · ")}
          </p>
        </Show>
        <Show when={!settled()}>
          <p class="muted global-roster-reading" role="status">
            {global.loading}
          </p>
        </Show>
        <div class="global-roster-groups" hidden={empty()}>
          <For each={projects()} keyed={(project) => project.id}>
            {(project) => (
              // A group that fails counts as read but neither empty nor in the
              // list without roles; trying again reads it afresh.
              <Errored
                fallback={(error, reset) => (
                  <Failed
                    project={project()}
                    error={error()}
                    report={report}
                    onRetry={() => {
                      report(project().id, undefined);
                      reset();
                    }}
                  />
                )}
              >
                <ProjectGroup
                  project={project()}
                  hold={press.hold}
                  report={report}
                />
              </Errored>
            )}
          </For>
        </div>
        <Show when={teamless().length > 0}>
          <section
            class="team-section global-roster-teamless"
            aria-labelledby="global-roster-teamless"
          >
            <div class="team-section-head">
              <h3 id="global-roster-teamless">
                {includesSingle()
                  ? global.withoutConfiguredAgents
                  : global.teamless}
              </h3>
              <span class="count">{strings.number(teamless().length)}</span>
            </div>
            <ul class="global-roster-teamless-list">
              <For each={teamless()} keyed={(project) => project.id}>
                {(project) => (
                  <li data-project={project().key}>
                    <span
                      class="global-roster-teamless-name"
                      title={project().name}
                    >
                      {project().name}
                    </span>
                    <Show when={source.core}>
                      {(core) => (
                        <ProjectWithoutRoles
                          project={project()}
                          core={core()}
                          hand={known(project())?.hand?.() ?? []}
                        />
                      )}
                    </Show>
                    <Show when={!known(project())?.handCount}>
                      <span class="muted global-roster-no-roles">
                        {isSingle(project())
                          ? global.agentNotStarted
                          : global.noRoles}
                      </span>
                    </Show>
                  </li>
                )}
              </For>
            </ul>
          </section>
        </Show>
      </Loading>
    </div>
  );
  return <ChargeNoticeScope>{content()}</ChargeNoticeScope>;
}
