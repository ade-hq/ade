import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
  useContext,
} from "solid-js";
import {
  ProjectTerminals,
  createProjectTerminals,
  type TerminalCommands,
} from "../core/ProjectTerminals";
import {
  ProjectRunButton,
  ProjectRunSettings,
  createProjectRun,
} from "../core/ProjectRun";
import { editorSupported } from "../core/Editor";
import { CoreRoster, createCoreRoster } from "../core/CoreRoster";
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
import { folderName } from "../format";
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
  registerTerminalCommands(commands: TerminalCommands): () => void;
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
  const controls = useControlActions();
  const modeChange = createAction(core);
  const enableTeamHint = createUniqueId();
  const [adding, setAdding] = createSignal(false);
  const [openingFromTerminals, setOpeningFromTerminals] = createSignal(false);
  const ownerConnection = () =>
    terminals && terminals.client()?.welcome.principal.kind === "owner";
  const openAddRole = () => {
    if (!terminals) return;
    const connected = terminals.client();
    const control = controls();
    if (!connected || (single() && !control && !ownerConnection())) return;
    terminals.action.clear();
    setOpeningFromTerminals(true);
    if (single()) {
      void modeChange
        .run(() =>
          control
            ? control.setAgentMode(projectId, "team")
            : connected.request("settings.set", {
                id: "agent_mode",
                value: "team",
                project_id: projectId,
              }),
        )
        .then((ok) => {
          if (!ok) setOpeningFromTerminals(false);
        });
    }
  };
  createEffect(
    () => openingFromTerminals() && !single(),
    (open) => {
      if (!open) return;
      setOpeningFromTerminals(false);
      if (props.active && tabs.selected() === "terminals") {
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
  if (terminals) {
    const commands: TerminalCommands = {
      available: () =>
        !props.project.sandbox &&
        props.project.state === "ok" &&
        !terminals.busy(),
      launch(program) {
        tabs.select("terminals");
        terminals.launch(program);
        onSettled(() =>
          document
            .querySelector<HTMLElement>(".project-terminals h4")
            ?.focus({ preventScroll: true }),
        );
      },
    };
    createEffect(
      () => props.active,
      (active) => {
        if (active) return props.registerTerminalCommands(commands);
      },
    );
  }

  return (
    <article class="project-page" aria-labelledby="project-title">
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
          agentsLive={
            terminals && roster ? (
              <CoreRoster
                controls={terminals}
                roster={roster}
                onOpen={openTerminal}
                adding={adding()}
                onAdd={setAdding}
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
                  open={props.active && tabs.selected() === "agents"}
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
                roleEntry={() => (
                  <Show
                    when={
                      terminalControls().roleAvailable() &&
                      (!single() || controls() || ownerConnection())
                    }
                  >
                    <div class="terminal-role-entry">
                      <button
                        type="button"
                        class="ov-button"
                        disabled={
                          modeChange.running() || terminalControls().busy()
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
