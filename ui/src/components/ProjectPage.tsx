import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
  useContext,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { arriving, arrivalTicket, expectArrival } from "../actions/arrival";
import {
  focusWhen,
  projectHosts,
  whenTrue,
  type ProjectHost,
} from "../actions/hosts";
import {
  ProjectTerminals,
  createProjectTerminals,
} from "../core/ProjectTerminals";
import {
  ProjectRunButton,
  ProjectRunSettings,
  createProjectRun,
} from "../core/ProjectRun";
import { editorSupported } from "../core/Editor";
import {
  CoreRoster,
  createCoreRoster,
  startWaitingRole,
} from "../core/CoreRoster";
import type { RoleLaunchDefaults } from "../core/CoreRoleForm";
import { createRoleAdoption } from "../core/RoleAdoption";
import { useControlActions } from "../core/ApprovalRows";
import { ErrorMessage, createAction } from "../core/parts";
import { CoreProjectRemoval } from "../core/SettingsPanel";
import { AgentLimits, SingleAgent, StartForm } from "../core/SingleAgent";
import { CoreWorktreeTab } from "../core/WorktreePanel";
import {
  ProjectsSourceContext,
  singleAgentMode,
  type Project,
} from "../data/projects-source";
import { desktopWindow } from "../desktop";
import { folderName, isRendered } from "../format";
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
import { OwnerPages } from "../team/OwnerPages";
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
  const [ownerPages, setOwnerPages] = createSignal({
    enabled: false,
    canImport: false,
  });
  createEffect(
    () => core?.terminalClient()?.welcome,
    (welcome) => {
      if (welcome)
        setOwnerPages({
          enabled: welcome.features.includes("owner_pages"),
          canImport:
            desktopWindow() !== null && welcome.principal.kind === "owner",
        });
    },
  );
  const hasOwnerPages = () =>
    !single() && !props.project.sandbox && ownerPages().enabled;
  const agentSection = () =>
    props.navigation.agentSection(projectId) ?? "roles";
  const rolesOpen = () => !hasOwnerPages() || agentSection() === "roles";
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
  const roleAdoption = terminals && createRoleAdoption(terminals);
  const roster =
    terminals &&
    createCoreRoster(terminals, () => core?.liveRoles?.(projectId) ?? null);
  const controls = useControlActions();
  const modeChange = createAction(core);
  const enableTeamHint = createUniqueId();
  const [adding, setAdding] = createSignal(false);
  const [terminalDefaults, setTerminalDefaults] =
    createSignal<RoleLaunchDefaults>();
  const [openingFromTerminals, setOpeningFromTerminals] = createSignal<{
    defaults?: RoleLaunchDefaults;
  }>();
  const ownerConnection = () =>
    terminals && terminals.client()?.welcome.principal.kind === "owner";
  const canAddRole = () =>
    terminals?.roleAvailable() &&
    (!single() || controls() || ownerConnection());
  const enableTeam = async () => {
    if (!single()) return true;
    const connected = terminals?.client();
    const control = controls();
    if (!connected || (!control && !ownerConnection())) return false;
    return modeChange.run(() =>
      control
        ? control.setAgentMode(projectId, "team")
        : connected.request("settings.set", {
            id: "agent_mode",
            value: "team",
            project_id: projectId,
          }),
    );
  };
  const openAddRole = () => {
    if (!terminals?.client() || !canAddRole()) return;
    terminals.action.clear();
    setOpeningFromTerminals({});
    if (single()) {
      void enableTeam().then((ok) => {
        if (!ok) setOpeningFromTerminals(undefined);
      });
    }
  };
  createEffect(
    () => !single() && openingFromTerminals(),
    (open) => {
      if (!open) return;
      setOpeningFromTerminals(undefined);
      if (props.active && tabs.selected() === "terminals") {
        if (!adding()) setTerminalDefaults(open.defaults);
        setAdding(true);
        tabs.select("agents");
      }
    },
  );
  // ADE-182: a row of the global «Агенты» names its role in the address.
  showRosterTarget(projectId, roster || undefined, () => openTeam);
  const openTerminal = (id: string, view?: "terminal" | "dialogue") => {
    if (!terminals) return;
    terminals.setChosen(id);
    if (view) terminals.setRoleView(view);
    tabs.select("terminals");
  };
  function renderAgentSections(roles: () => JSX.Element) {
    if (!core) return roles();
    return (
      <OwnerPages
        core={core}
        project={projectId}
        projectName={props.project.name}
        active={props.active && tabs.selected() === "agents"}
        canImport={ownerPages().canImport}
        section={agentSection()}
        roles={roles}
        href={(section) => props.navigation.href(projectId, "agents", section)}
        select={(section) =>
          props.navigation.selectTab(projectId, "agents", section)
        }
        openTerminal={openTerminal}
      />
    );
  }
  const [editorCheckout, setEditorCheckout] = createSignal("");
  const projectEditorFolder = () =>
    editorSupported() && props.project.state === "ok"
      ? props.project.path
      : undefined;
  const editorWorktrees = createMemo(() =>
    projectEditorFolder() ? (terminals?.worktrees() ?? []) : [],
  );
  const selectedCheckout = () =>
    editorWorktrees().find((tree) => tree.id === editorCheckout());
  const editorFolders = () => [
    { value: "", label: strings.editor.projectFolder },
    ...editorWorktrees().map((tree) => ({
      value: tree.id,
      label: folderName(tree),
      description: tree.path,
    })),
  ];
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
  /**
   * `then` once the roster knows the role: its read has answered, or the
   * role is in it. A role the palette found may come before the roster's
   * first read (review B7).
   */
  const whenRoleKnown = (roleId: string, then: () => void) => {
    if (!roster) {
      then();
      return;
    }
    const known = () =>
      roster.read().state !== "pending" ||
      roster.waiting().some((role) => role.id === roleId) ||
      roster.terminals().some((terminal) => terminal.agent?.role_id === roleId);
    if (known()) then();
    else whenTrue(known, then);
  };
  const host: ProjectHost = {
    visible: () => Boolean(article && isRendered(article)),
    openTask(taskKey, messageId) {
      if (!openTeam) {
        tabs.select("tasks");
        return;
      }
      if (!messageId) {
        openTeam({ kind: "task", id: taskKey });
        return;
      }
      let arrival;
      if (arrivalTicket()) {
        let waiting = true;
        const active = expectArrival({ pending: () => waiting });
        arrival = {
          quiet: arriving(),
          active: () => waiting && active(),
          finish: () => {
            waiting = false;
          },
        };
      }
      openTeam({
        kind: "task",
        id: taskKey,
        message: { id: messageId, arrival },
      });
    },
    busy: () => (terminals ? terminals.busy() : false),
    openEditor() {
      const buttons = article?.querySelectorAll<HTMLButtonElement>(
        '[data-action="project.openInEditor"]',
      );
      [...(buttons ?? [])].find(isRendered)?.click();
    },
    // Review B1: a team role starts at once, as its row's «Запустить» does;
    // a single-agent project's agent opens its start form on «Обзор».
    startRole(roleId) {
      if (single() || !terminals || !roster) {
        host.openRole(roleId);
        return;
      }
      tabs.select("agents");
      // Whether the role still waits is the roster's answer, not the
      // palette's: it may have started meanwhile.
      whenRoleKnown(roleId, () => {
        const role = roster.waiting().find((each) => each.id === roleId);
        if (!role || terminals.busy()) {
          host.openRole(roleId);
          return;
        }
        // The row becomes the agent's row once its tab comes.
        const cancelFocus = focusWhen(() => {
          const tab = roster
            .terminals()
            .find((terminal) => terminal.agent?.role_id === roleId);
          return tab
            ? article?.querySelector<HTMLElement>(
                `[data-opener="roster:${CSS.escape(tab.id)}"]`,
              )
            : null;
        }, 10000);
        startWaitingRole(terminals, role, cancelFocus);
      });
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
      whenRoleKnown(roleId, () => {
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
      });
    },
  };
  onSettled(() => projectHosts.register(projectId, host));

  return (
    <article
      class="project-page"
      aria-labelledby="project-title"
      data-project-page={projectId}
      ref={(element) => (article = element)}
    >
      <BackButton onBack={props.navigation.back} />
      <ProjectHeader
        project={props.project}
        editorFolder={
          tabs.selected() === "code" ? undefined : projectEditorFolder()
        }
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
          agentsLayout={hasOwnerPages() ? renderAgentSections : undefined}
          rolesOpen={rolesOpen()}
          agentsLive={
            terminals && roster && roleAdoption ? (
              <CoreRoster
                controls={terminals}
                roster={roster}
                adoption={roleAdoption}
                onOpen={openTerminal}
                adding={adding()}
                terminalDefaults={terminalDefaults()}
                onAdd={(open) => {
                  if (!open) setTerminalDefaults(undefined);
                  setAdding(open);
                }}
                taskOf={(roleId) => roleTask(team.settled(), roleId)}
              />
            ) : undefined
          }
          agentsLaunch={
            terminals ? (
              <Show
                when={
                  terminals.roleAvailable() && !terminals.roleTab() && !adding()
                }
              >
                <StartForm
                  controls={terminals}
                  open={
                    props.active && tabs.selected() === "agents" && rolesOpen()
                  }
                  onTerminals={() => tabs.select("terminals")}
                  onStarted={() => tabs.select("terminals")}
                />
              </Show>
            ) : undefined
          }
        />
        <Show when={terminals}>
          {(terminalControls) => (
            <TabSlot tab="terminals" tabs={tabs}>
              <Show when={modeChange.error()}>
                {(error) => <ErrorMessage error={error()} />}
              </Show>
              <ProjectTerminals
                controls={terminalControls()}
                open={props.active && tabs.selected() === "terminals"}
                sandbox={props.project.sandbox}
                standaloneAction={(terminal, client) => {
                  if (!roleAdoption) return;
                  const adoption = roleAdoption.forTerminal(
                    terminal,
                    client,
                    (_button, defaults) => {
                      terminalControls().action.clear();
                      setOpeningFromTerminals({ defaults });
                    },
                    enableTeam,
                  );
                  return (
                    <Show when={canAddRole()}>
                      <Show when={adoption.visible()}>
                        <button
                          type="button"
                          class="terminal-adopt ov-button"
                          disabled={
                            adding() ||
                            modeChange.running() ||
                            terminalControls().busy() ||
                            roleAdoption.checking()
                          }
                          aria-describedby={
                            adoption.reason() ? adoption.id : undefined
                          }
                          onClick={(event) =>
                            void adoption.check(event.currentTarget)
                          }
                        >
                          {adoption.label(
                            single()
                              ? strings.team.roster.live.enableTeamAdoption
                              : undefined,
                          )}
                        </button>
                      </Show>
                      <Show when={adoption.reason()}>
                        {(reason) => (
                          <p
                            class="terminal-adopt-reason muted"
                            id={adoption.id}
                            role="status"
                          >
                            {reason()}
                          </p>
                        )}
                      </Show>
                    </Show>
                  );
                }}
                roleEntry={() => (
                  <Show when={canAddRole()}>
                    <div class="terminal-role-entry">
                      <button
                        type="button"
                        class="ov-button"
                        disabled={
                          modeChange.running() ||
                          terminalControls().busy() ||
                          roleAdoption?.checking()
                        }
                        aria-describedby={single() ? enableTeamHint : undefined}
                        onClick={openAddRole}
                      >
                        {single()
                          ? strings.team.roster.live.enableTeam
                          : strings.team.roster.add}
                      </button>
                      <Show when={single()}>
                        <p class="muted" id={enableTeamHint}>
                          {strings.team.roster.live.enableTeamHint}
                        </p>
                      </Show>
                    </div>
                  </Show>
                )}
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
          <CodeTab
            project={props.project}
            editorFolder={selectedCheckout()?.path ?? projectEditorFolder()}
            folders={editorFolders()}
            checkout={selectedCheckout()?.id ?? ""}
            selectCheckout={setEditorCheckout}
          />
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
