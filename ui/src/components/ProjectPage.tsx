import { Show, onSettled, useContext } from "solid-js";
import { focusWhen, projectHosts, type ProjectHost } from "../actions/hosts";
import {
  ProjectTerminals,
  createProjectTerminals,
} from "../core/ProjectTerminals";
import {
  ProjectRunButton,
  ProjectRunSettings,
  createProjectRun,
} from "../core/ProjectRun";
import {
  CoreRoster,
  createCoreRoster,
  startWaitingRole,
} from "../core/CoreRoster";
import { CoreProjectRemoval } from "../core/SettingsPanel";
import { AgentLimits, SingleAgent, StartForm } from "../core/SingleAgent";
import { CoreWorktreeTab } from "../core/WorktreePanel";
import {
  ProjectsSourceContext,
  singleAgentMode,
  type Project,
} from "../data/projects-source";
import { desktopWindow } from "../desktop";
import { isRendered } from "../format";
import { hasDemoMeetings } from "../meetings/demo";
import { MeetingsPanel } from "../meetings/MeetingsPanel";
import type { Navigation } from "../navigation";
import { CiTab } from "../overview/CiTab";
import { CodeTab } from "../overview/CodeTab";
import { syncDeployPreference } from "../overview/deploy-preference";
import { createOverviewLinks } from "../overview/links";
import { Overview } from "../overview/Overview";
import { OverviewSourceContext } from "../overview/overview-source";
import { SettingsTab } from "../overview/SettingsTab";
import { TabSlot } from "../overview/TabSlot";
import { WorktreeTab } from "../overview/WorktreeTab";
import { ProjectHeader } from "../shell/ProjectHeader";
import { strings } from "../strings";
import { createProjectTeam, roleTask } from "../team/project-team";
import { ProjectTabBar, createProjectTabs } from "../team/ProjectTabs";
import { showRosterTarget } from "../team/roster-target";
import { TeamPanels, type TeamTarget } from "../team/TeamWork";
import { ChevronLeft } from "./icons";

const text = strings.page;

export function BackButton(props: { onBack: () => void }) {
  return (
    <button type="button" class="back" onClick={() => props.onBack()}>
      <ChevronLeft />
      {text.back}
    </button>
  );
}

export function ProjectPage(props: {
  project: Project;
  active: boolean;
  navigation: Navigation;
}) {
  const projectId = props.project.id;
  // On the real source the Worktree and Settings tabs act through the core.
  const core = useContext(ProjectsSourceContext).core;
  const meetings =
    !props.project.sandbox &&
    (core ? desktopWindow() !== null : hasDemoMeetings(projectId));
  if (core && !props.project.sandbox)
    syncDeployPreference(core, () => (props.active ? projectId : null));
  // Single-agent mode puts the agent on Overview and keeps the project board.
  const single = () => singleAgentMode(props.project, Boolean(core));
  // The task journal supplies the team's tasks and questions.
  const team = createProjectTeam(() => projectId);
  const ci = useContext(OverviewSourceContext).watchCi?.(() =>
    props.active ? projectId : null,
  );
  // ADE-73: «Терминалы» holds the core's terminals, so only with the core.
  const tabs = createProjectTabs(
    () => props.navigation.tab(projectId),
    (tab) => props.navigation.selectTab(projectId, tab),
    () => [
      ...(single() ? (["agents"] as const) : []),
      ...(core ? [] : (["terminals"] as const)),
      ...(meetings ? [] : (["meetings"] as const)),
    ],
  );
  // The team panels hand over how to open a task or an agent in them.
  let openTeam: ((target: TeamTarget) => void) | undefined;
  const links = createOverviewLinks(tabs, (target) => openTeam?.(target));
  const terminals = core && createProjectTerminals(core, () => projectId);
  const roster =
    terminals &&
    createCoreRoster(terminals, () => core?.liveRoles?.(projectId) ?? null);
  // ADE-182: a row of the global «Агенты» names its role in the address.
  showRosterTarget(projectId, roster || undefined, () => openTeam);
  const openTerminal = (id: string, view?: "terminal" | "dialogue") => {
    if (!terminals) return;
    terminals.setChosen(id);
    if (view) terminals.setRoleView(view);
    tabs.select("terminals");
  };
  const run =
    core &&
    createProjectRun(
      core,
      projectId,
      () => props.active,
      openTerminal,
      () => !single(),
    );
  // ADE-281: the palette opens an agent where the project shows it: its row
  // on «Агенты», or «Обзор» in single-agent mode.
  let article: HTMLElement | undefined;
  const host: ProjectHost = {
    visible: () => Boolean(article && isRendered(article)),
    busy: () => (terminals ? terminals.busy() : false),
    // Review B1: a team role starts at once, as its row's «Запустить» does;
    // a single-agent project's agent opens its start form on «Обзор».
    startRole(roleId) {
      const role = roster?.waiting().find((each) => each.id === roleId);
      if (single() || !terminals || !roster || !role || terminals.busy()) {
        host.openRole(roleId);
        return;
      }
      tabs.select("agents");
      startWaitingRole(terminals, role);
      // The row becomes the agent's row once its tab comes.
      focusWhen(() => {
        const tab = roster
          .terminals()
          .find((terminal) => terminal.agent?.role_id === roleId);
        return tab
          ? article?.querySelector<HTMLElement>(
              `[data-opener="roster:${CSS.escape(tab.id)}"]`,
            )
          : null;
      }, 10000);
    },
    openRole(roleId) {
      if (single()) {
        tabs.select("overview");
        return;
      }
      tabs.select("agents");
      if (!roster) {
        requestAnimationFrame(() => openTeam?.({ kind: "agent", id: roleId }));
        return;
      }
      const tab = roster
        .terminals()
        .find((terminal) => terminal.agent?.role_id === roleId);
      const waiting = roster.waiting().find((role) => role.id === roleId);
      const selector = tab
        ? `[data-opener="roster:${CSS.escape(tab.id)}"]`
        : waiting
          ? `[data-role-key="${CSS.escape(waiting.key)}"] .agent-row-actions button`
          : null;
      if (selector)
        focusWhen(() => article?.querySelector<HTMLElement>(selector));
    },
  };
  onSettled(() => projectHosts.register(projectId, host));

  return (
    <article
      class="project-page"
      aria-labelledby="project-title"
      ref={(element) => (article = element)}
    >
      <BackButton onBack={props.navigation.back} />
      <ProjectHeader
        project={props.project}
        run={
          run ? (
            <Show when={run.available()}>
              <ProjectRunButton
                run={run}
                showResultNotice={tabs.selected() !== "terminals"}
                edit={() => tabs.select("settings")}
                openTerminal={(id) => openTerminal(id, "terminal")}
                outputHref={(id) => {
                  const url = new URL(
                    props.navigation.href(projectId, "terminals"),
                    location.href,
                  );
                  url.searchParams.set("terminal", id);
                  return url.pathname + url.search;
                }}
                openAgent={(id) => {
                  if (single()) tabs.select("overview");
                  else if (id && openTeam) openTeam({ kind: "agent", id });
                  else tabs.select("agents");
                }}
              />
            </Show>
          ) : undefined
        }
      />

      <ProjectTabBar tabs={tabs} />

      {/* From 64rem only the tab body scrolls. */}
      <div class="project-body">
        <div
          role="tabpanel"
          id={tabs.ids("overview").panel}
          aria-labelledby={tabs.ids("overview").tab}
          class="project-panel project-panel-overview"
          hidden={tabs.selected() !== "overview"}
        >
          <Overview
            project={props.project}
            team={team}
            coreTeam={
              roster && terminals
                ? { roster, controls: terminals, openTerminal }
                : undefined
            }
            links={links}
            ci={ci?.()}
            open={props.active && tabs.selected() === "overview"}
            single={single()}
            agent={
              terminals && single()
                ? (blocks) => (
                    <SingleAgent
                      controls={terminals}
                      open={props.active && tabs.selected() === "overview"}
                      onTerminals={() => links.onTab("terminals")}
                    >
                      {blocks}
                    </SingleAgent>
                  )
                : undefined
            }
            agentLimits={
              terminals && single() ? (
                <AgentLimits controls={terminals} />
              ) : undefined
            }
          />
        </div>

        <TeamPanels
          projectId={props.project.id}
          active={props.active}
          single={single()}
          team={team}
          ids={tabs.ids}
          selected={tabs.selected()}
          onTab={(tab) => tabs.select(tab)}
          onLink={(open) => (openTeam = open)}
          agentsLive={
            terminals && roster ? (
              <CoreRoster
                controls={terminals}
                roster={roster}
                onOpen={openTerminal}
                taskOf={(roleId) => roleTask(team.settled(), roleId)}
              />
            ) : undefined
          }
          agentsLaunch={
            terminals ? (
              <Show when={terminals.roleAvailable() && !terminals.roleTab()}>
                <StartForm
                  controls={terminals}
                  open={props.active && tabs.selected() === "agents"}
                  onTerminals={() => tabs.select("terminals")}
                  onStarted={() => tabs.select("terminals")}
                />
              </Show>
            ) : undefined
          }
        />
        <Show when={terminals}>
          {(controls) => (
            <TabSlot tab="terminals" tabs={tabs}>
              <ProjectTerminals
                controls={controls()}
                open={props.active && tabs.selected() === "terminals"}
                sandbox={props.project.sandbox}
                agentTab={
                  single()
                    ? strings.projectTabs.tabs.overview
                    : strings.projectTabs.tabs.agents
                }
              />
            </TabSlot>
          )}
        </Show>
        <TabSlot tab="code" tabs={tabs}>
          <CodeTab project={props.project} />
        </TabSlot>
        <TabSlot tab="worktree" tabs={tabs}>
          {core && terminals ? (
            <CoreWorktreeTab
              core={core}
              project={props.project}
              open={props.active && tabs.selected() === "worktree"}
            />
          ) : (
            <WorktreeTab project={props.project} />
          )}
        </TabSlot>
        <TabSlot tab="ci" tabs={tabs}>
          <CiTab project={props.project} ci={ci?.()} />
        </TabSlot>
        <Show when={meetings}>
          <TabSlot tab="meetings" tabs={tabs}>
            <Show
              when={core}
              fallback={
                <MeetingsPanel
                  projectId={projectId}
                  open={props.active && tabs.selected() === "meetings"}
                />
              }
            >
              {(actions) => (
                <Show
                  when={actions().terminalClient()}
                  keyed
                  fallback={<p role="status">{strings.meetings.loading}</p>}
                >
                  {(client) => (
                    <MeetingsPanel
                      client={client}
                      projectId={projectId}
                      open={props.active && tabs.selected() === "meetings"}
                    />
                  )}
                </Show>
              )}
            </Show>
          </TabSlot>
        </Show>
        <TabSlot tab="settings" tabs={tabs}>
          <SettingsTab
            project={props.project}
            core={core}
            open={props.active && tabs.selected() === "settings"}
            run={
              run ? (
                <Show when={run.available()}>
                  <ProjectRunSettings run={run} />
                </Show>
              ) : undefined
            }
            remove={
              core ? (
                <CoreProjectRemoval
                  core={core}
                  project={props.project}
                  onRemoved={() => {
                    if (props.navigation.projectId() === projectId)
                      props.navigation.back();
                  }}
                />
              ) : undefined
            }
          />
        </TabSlot>
      </div>
    </article>
  );
}
