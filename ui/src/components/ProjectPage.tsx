import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  onSettled,
  useContext,
  untrack,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { arriving, arrivalTicket, expectArrival } from "../actions/arrival";
import {
  focusWhen,
  projectHosts,
  terminalsHosts,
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
  type RoleForm,
} from "../core/CoreRoster";
import type { RoleLaunchDefaults } from "../core/CoreRoleForm";
import { createClientPick } from "../core/launch-account";
import { createKeptForms } from "../core/kept-forms";
import { closeWhenStarted } from "../core/sent-role";
import {
  createHandDraft,
  createReplaceDraft,
  createRoleDraft,
} from "../core/start-draft";
import { createRoleAdoption } from "../core/RoleAdoption";
import { CoreProjectRemoval } from "../core/SettingsPanel";
import { createSingleStartSelection } from "../core/start-selection";
import {
  AgentIdle,
  AgentLimits,
  SingleAgent,
  SavedSingleAgent,
  StartForm,
} from "../core/SingleAgent";
import { CoreWorktreeTab } from "../core/WorktreePanel";
import type { RolePlaces } from "../core/RolePlace";
import { agentFolder, agentTask, taskFolder } from "../core/worktree-people";
import {
  ProjectsSourceContext,
  leadingAgentTerminal,
  singleAgentMode,
  type Project,
  type Worktree,
} from "../data/projects-source";
import { desktopWindow } from "../desktop";
import { folderName, isRendered } from "../format";
import { hasDemoMeetings } from "../meetings/demo";
import { MeetingsPanel } from "../meetings/MeetingsPanel";
import type { Navigation } from "../navigation";
import type { Common_Terminal } from "../ipc/wire.generated";
import { CiTab } from "../overview/CiTab";
import { CodeTab } from "../overview/CodeTab";
import { agentsFirst } from "../overview/folder-changes";
import { syncDeployPreference } from "../overview/deploy-preference";
import { createOverviewLinks } from "../overview/links";
import { Overview } from "../overview/Overview";
import { OverviewSourceContext } from "../overview/overview-source";
import { SettingsTab } from "../overview/SettingsTab";
import { TabSlot } from "../overview/TabSlot";
import { WorktreeTab } from "../overview/WorktreeTab";
import { ProjectHeader } from "../shell/ProjectHeader";
import { UsersIcon } from "../shell/icons";
import { shownRoleTitle } from "../team/role-titles";
import { strings } from "../strings";
import { availableRoleName } from "../team/team-source";
import type { TaskPlaces } from "../team/PartyLink";
import { createProjectTeam, roleTask } from "../team/project-team";
import { OwnerPages } from "../team/OwnerPages";
import { ProjectTabBar, createProjectTabs } from "../team/ProjectTabs";
import { keepShown, showRosterTarget } from "../team/roster-target";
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
  // A memo: every connection sets the pages again, and «Агенты» would be drawn
  // anew with them, without what was typed into its forms (ADE-670).
  const hasOwnerPages = createMemo(
    () => !single() && !props.project.sandbox && ownerPages().enabled,
  );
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
  const terminals =
    core &&
    createProjectTerminals(
      core,
      () => projectId,
      createReplaceDraft(projectId),
    );
  createEffect(single, (single) => {
    if (single) terminals?.leaveLetters();
  });
  /** What stands in the forms that start an agent. */
  const keptForms = createKeptForms(projectId);
  const [chosenSingleClient, setSingleClient] = createClientPick(
    () => terminals?.savedChoice("agent"),
    keptForms.client,
  );
  const singleTerminal = createMemo(() =>
    leadingAgentTerminal(terminals?.terminals() ?? []),
  );
  const roster =
    terminals &&
    createCoreRoster(terminals, () => core?.liveRoles?.(projectId) ?? null);
  const waitingSingle = () =>
    roster?.waiting().find((role) => role.key === "agent");
  const waitingPm = () => roster?.waiting().some((role) => role.key === "pm");
  const singleClient = () =>
    chosenSingleClient() ?? singleTerminal()?.agent?.client ?? "claude_code";
  const overviewOpen = () => props.active && tabs.selected() === "overview";
  const terminalsOpen = () => props.active && tabs.selected() === "terminals";
  const canStartFromTerminals = () =>
    singleTerminal()?.state !== "running" &&
    singleTerminal()?.state !== "starting";
  const singleStart =
    terminals &&
    createSingleStartSelection(
      terminals,
      singleClient,
      () =>
        single() &&
        !waitingSingle() &&
        ((overviewOpen() && !singleTerminal()) ||
          (terminalsOpen() && canStartFromTerminals())),
      chosenSingleClient,
    );
  const roleAdoption = terminals && createRoleAdoption(terminals, single);
  /** What stands in the start form of each place, until an agent of the project starts. */
  const startDrafts = {
    overview: keptForms.overview,
    agents: keptForms.agents,
    terminals: keptForms.terminals,
    hand: createHandDraft(),
  };
  createEffect(
    () =>
      terminals
        ?.terminals()
        .some(
          ({ agent, state }) =>
            agent && (state === "starting" || state === "running"),
        ),
    (runs) => {
      if (runs) for (const draft of Object.values(startDrafts)) draft.clear();
    },
  );
  const roleDraft = keptForms.role;
  const pmDraft = keptForms.pm;
  const openRoleForm = { kind: "role", draft: roleDraft } as const;
  const openPmForm = { kind: "pm", draft: pmDraft } as const;
  const [adding, setAdding] = createSignal<RoleForm | undefined>(
    untrack(() => {
      if (pmDraft.opened[0]()) return openPmForm;
      if (roleDraft.opened[0]()) return openRoleForm;
    }),
  );
  const addRole = (defaults?: RoleLaunchDefaults) => {
    const form: RoleForm = defaults
      ? { kind: "adopt", draft: createRoleDraft(), defaults }
      : openRoleForm;
    pmDraft.opened[1](false);
    roleDraft.opened[1](!defaults);
    setAdding(form);
    return form;
  };
  const closeRoleForm = () => {
    adding()?.draft.clear();
    setAdding(undefined);
  };
  // The answer to a start was lost, or the page was loaded again before it came.
  if (terminals && roster)
    for (const [kind, draft] of [
      ["role", roleDraft],
      ["pm", pmDraft],
    ] as const)
      closeWhenStarted(draft.key[0], {
        waits: terminals.action.running,
        roles: roster.roles,
        terminals: terminals.terminals,
        close(key) {
          const sent = terminals.attemptedLaunch();
          // What was said about the answer is settled with the form.
          if (sent?.op === "agent.start" && sent.args.role.key === key)
            terminals.action.clear();
          if (adding()?.kind === kind) closeRoleForm();
          else draft.clear();
        },
      });
  const [openingFromTerminals, setOpeningFromTerminals] = createSignal<{
    defaults?: RoleLaunchDefaults;
  }>();
  const canAddRole = () => !single() && terminals?.roleAvailable();
  const addPm = () => {
    if (!terminals || single() || !roster?.missingPm() || terminals.busy())
      return;
    terminals.action.clear();
    roleDraft.opened[1](false);
    if (pmDraft.kind[0]() === undefined) {
      pmDraft.name[1](
        availableRoleName("PM", roster.roles().map(shownRoleTitle)),
      );
      pmDraft.kind[1]("pm");
    }
    pmDraft.opened[1](true);
    setAdding(openPmForm);
    props.navigation.selectTab(projectId, "agents", "roles");
    onSettled(() =>
      article?.querySelector<HTMLElement>(".core-role-form h4")?.focus(),
    );
  };
  const openAddRole = () => {
    if (!terminals?.client() || !canAddRole()) return;
    terminals.action.clear();
    setOpeningFromTerminals({});
  };
  createEffect(
    () => !single() && openingFromTerminals(),
    (open) => {
      if (!open) return;
      setOpeningFromTerminals(undefined);
      if (props.active && tabs.selected() === "terminals") {
        if (open.defaults ? !adding() : adding()?.kind !== "role")
          addRole(open.defaults);
        tabs.select("agents");
      }
    },
  );
  // ADE-182: a row of the global «Агенты» names its role in the address.
  showRosterTarget(projectId, roster || undefined, () => openTeam);
  const openTerminal = (id: string, view?: "terminal" | "dialogue") => {
    if (!terminals) return;
    terminals.setChosen(id);
    if (view === "terminal") terminals.revealTerminal();
    else if (view === "dialogue") terminals.setRoleView(view);
    else terminals.leaveLetters();
    tabs.select("terminals");
  };
  const openTerminalsFromStart = () => {
    terminals?.leaveLetters();
    tabs.select("terminals");
  };
  const openLetters = (terminal: Common_Terminal) => {
    tabs.select("terminals");
    terminalsHosts.whenShown(projectId, (host) => host.showLetters(terminal));
  };
  // ADE-486: a task, its roles' terminals and its folder lead to each other.
  // The control that was pressed is on a tab hidden by then, so the focus
  // goes to where the press led.
  const showTerminal = (id: string) => {
    openTerminal(id, "terminal");
    focusWhen(() =>
      article?.querySelector<HTMLElement>(
        `[role="tab"][data-terminal="${CSS.escape(id)}"]`,
      ),
    );
  };
  const showFolder = (folder: Worktree) => {
    tabs.select("worktree");
    focusWhen(() => {
      const row = article?.querySelector<HTMLElement>(
        `[data-worktree="${CSS.escape(folder.id)}"]`,
      );
      // Only while it is where the press led: a click in a row that
      // could always take the focus would outline it.
      if (row && !row.hasAttribute("tabindex")) {
        row.tabIndex = -1;
        row.addEventListener("blur", () => row.removeAttribute("tabindex"), {
          once: true,
        });
      }
      return row;
    });
  };
  const taskPlaces: TaskPlaces = {
    terminal(roleId) {
      const id = roster
        ?.terminals()
        .find((terminal) => terminal.agent?.role_id === roleId)?.id;
      return id ? () => showTerminal(id) : undefined;
    },
    folder(task) {
      if (!core) return null;
      const found = taskFolder(task, core.worktrees(projectId));
      if (!found || typeof found === "string") return found;
      return {
        name: folderName(found),
        open: () => showFolder(found),
      };
    },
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
        team={team}
        roles={roles}
        href={(section) => props.navigation.href(projectId, "agents", section)}
        select={(section) =>
          props.navigation.selectTab(projectId, "agents", section)
        }
        openTerminal={openTerminal}
        openTask={links.onTask}
      />
    );
  }
  // The folder «Код» reads, and opens in an editor: the last one a person
  // came to by the list, a task or an agent; the main folder before that.
  const [codeFolder, setCodeFolder] = createSignal("");
  const projectEditorFolder = () =>
    editorSupported() && props.project.state === "ok"
      ? props.project.path
      : undefined;
  const selectedCheckout = () =>
    terminals?.worktrees().find((tree) => tree.id === codeFolder());
  const codeFolders = createMemo(
    () => [
      { value: "", label: strings.editor.projectFolder },
      ...agentsFirst(
        terminals?.worktrees() ?? [],
        terminals?.terminals() ?? [],
      ).map(({ folder, agents }) => ({
        value: folder.id,
        label: folderName(folder),
        description: folder.path,
        hint: agents.join(", ") || undefined,
      })),
    ],
    // A terminal reports often, and a project may have hundreds of folders:
    // draw the list again only when a folder or an agent in it changed.
    { equals: (a, b) => JSON.stringify(a) === JSON.stringify(b) },
  );
  const codeWorktree = () => {
    const tree =
      selectedCheckout() ??
      core?.worktrees(projectId)?.find((tree) => tree.location === "main");
    return tree && { id: tree.id, name: folderName(tree) };
  };
  // A task without a folder that is ready leads to the main one.
  const selectTaskFolder = (id: string | null) => {
    const tree = terminals?.worktrees().find((tree) => tree.id === id);
    setCodeFolder(tree?.id ?? "");
  };
  const folderTaskRead = () =>
    team.failed() ? "failed" : (team.settled()?.team.tasks ?? null);
  const letterTaskKeys = createMemo(
    () =>
      new Map(
        team
          .settled()
          ?.team.tasks.flatMap((task) =>
            task.recordId ? [[task.recordId, task.id] as const] : [],
          ),
      ),
  );
  const rolePlaces: RolePlaces | undefined =
    core && !props.project.sandbox
      ? {
          of(terminal) {
            const folder = agentFolder(terminal, core.worktrees(projectId));
            if (!folder) return null;
            const tasks = folderTaskRead();
            if (tasks === null) return { folder, task: "unread" };
            if (tasks === "failed") return { folder, task: tasks };
            const roleId = terminal.agent?.role_id ?? "";
            const held = roleTask(team.settled(), roleId) ?? null;
            return { folder, task: agentTask(tasks, folder, roleId, held) };
          },
          task: links.onTask,
          folder: showFolder,
          changes(folder) {
            setCodeFolder(folder.location === "main" ? "" : folder.id);
            links.onTab("code");
          },
        }
      : undefined;
  // Only a new choice of an agent moves the folder, not a change of its
  // terminal. A look at a plain shell keeps what the person chose.
  const chosenAgent = createMemo(() => {
    const terminal = terminals?.chosen();
    return terminal?.agent ? terminal.id : undefined;
  });
  createEffect(chosenAgent, (id) => {
    if (id) setCodeFolder(terminals?.chosen()?.worktree_id ?? "");
  });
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
      const button =
        [...(buttons ?? [])].find(isRendered) ??
        article?.querySelector<HTMLButtonElement>(
          ".project-head[data-compact] .project-details .project-head-ide",
        );
      button?.click();
    },
    // The wizard's waiting primary roles show their saved launch in the project.
    startRole(roleId, deadline, enter) {
      if (single() || !terminals || !roster) {
        enter?.stop();
        host.openRole(roleId);
        return;
      }
      const ticket = arrivalTicket();
      const mark = ticket?.mark() ?? 0;
      const release = ticket?.hold();
      const connected = core?.terminalClient();
      tabs.select("agents");
      const active = () =>
        article?.isConnected &&
        props.active &&
        tabs.selected() === "agents" &&
        rolesOpen() &&
        core?.terminalClient() === connected;
      const pressStart = (start: HTMLButtonElement, roleKey: string) => {
        const before = terminals.currentLaunchAttempt();
        start.click();
        const attempt = terminals.currentLaunchAttempt();
        if (
          attempt === before ||
          attempt?.op !== "agent.start" ||
          attempt.args.role.key !== roleKey
        ) {
          host.openRole(roleId);
          return;
        }
        focusWhen(() => {
          if (
            !active() ||
            terminals.currentLaunchAttempt() !== attempt ||
            attempt.startedTerminal === null
          )
            return false;
          const started = attempt.startedTerminal;
          if (!started) return;
          const tab = roster.terminals().find(({ id }) => id === started.id);
          if (!tab || tab.generation < started.generation) return;
          if (tab.generation > started.generation) return false;
          return article?.querySelector<HTMLElement>(
            `[data-opener="roster:${CSS.escape(started.id)}"]`,
          );
        }, null);
      };
      const finish = (
        step?: () => void,
        { keepChoosingEnter = false } = {},
      ) => {
        if (!keepChoosingEnter) enter?.stop();
        if (step) {
          if (ticket) ticket.act(step);
          else step();
        }
        release?.();
      };
      const open = () => host.openRole(roleId);
      const wait = () => requestAnimationFrame(look);
      let sought = false;
      let sawBusy = false;
      const look = () => {
        if (!active() || ticket?.stale(mark)) return finish();
        if (performance.now() >= deadline || terminals.busy())
          return finish(open);

        const role = roster.waiting().find((each) => each.id === roleId);
        if (!role) {
          if (roster.read().state === "pending") return wait();
          return finish(open);
        }
        if (role.key === "pm") return finish(open);
        if (!sought) {
          roster.seek(roleId);
          sought = true;
        }
        const row = article?.querySelector(
          `.agent-row-waiting[data-role-key="${CSS.escape(role.key)}"]`,
        );
        if (!row || !isRendered(row)) return wait();
        const start = row.querySelector<HTMLButtonElement>(
          "button[data-waiting-start]",
        );
        if (start?.getAttribute("aria-busy") === "true") {
          sawBusy = true;
          return wait();
        }
        if (
          !start ||
          start.disabled ||
          start.getAttribute("aria-disabled") === "true" ||
          !isRendered(start)
        )
          return finish(open);
        const choosingEnter = sawBusy ? enter?.state() : undefined;
        if (choosingEnter === "down") return wait();
        // The choosing Enter can repeat while openRole waits to focus Start.
        if (choosingEnter === "held")
          return finish(open, { keepChoosingEnter: true });
        finish(() => pressStart(start, role.key));
      };
      requestAnimationFrame(look);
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
        roster.seek(roleId);
        const tab = roster
          .terminals()
          .find((terminal) => terminal.agent?.role_id === roleId);
        const waiting = roster.waiting().find((role) => role.id === roleId);
        const selector = tab
          ? `[data-opener="roster:${CSS.escape(tab.id)}"]`
          : waiting
            ? `[data-role-key="${CSS.escape(waiting.key)}"] [data-waiting-start]`
            : null;
        if (selector)
          focusWhen(() => {
            const row = article?.querySelector<HTMLElement>(selector);
            // ADE-809: the rows may still grow. An arrival never scrolls.
            if (row && isRendered(row) && !arriving()) keepShown(row, selector);
            return row;
          });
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
        terminals={
          !props.project.sandbox &&
          terminalsOpen() &&
          Boolean(terminals?.terminals().length)
        }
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
                ? {
                    roster,
                    controls: terminals,
                    openTerminal,
                    openLetters,
                    addPm: single() ? undefined : addPm,
                  }
                : undefined
            }
            links={links}
            ci={ci?.()}
            open={overviewOpen()}
            single={single()}
            agent={
              terminals && roleAdoption && single()
                ? (blocks) => (
                    <SingleAgent
                      controls={terminals}
                      open={overviewOpen()}
                      terminal={singleTerminal()}
                      waitingRole={waitingSingle()}
                      startClient={singleClient()}
                      pickedClient={chosenSingleClient()}
                      startSelection={singleStart?.()}
                      onStartClient={setSingleClient}
                      adoption={roleAdoption}
                      modeHref={props.navigation.href(projectId, "settings")}
                      onMode={() => {
                        focusWhen(() =>
                          article?.querySelector<HTMLButtonElement>(
                            ".control-project-mode button",
                          ),
                        );
                      }}
                      onOpenTerminal={(id) => openTerminal(id, "terminal")}
                      onTerminals={() => links.onTab("terminals")}
                      places={rolePlaces}
                      draft={startDrafts.overview}
                      handDraft={startDrafts.hand}
                    >
                      {blocks}
                    </SingleAgent>
                  )
                : undefined
            }
            agentLimits={
              terminals && single() ? (
                <Show
                  when={
                    (!waitingSingle() || singleTerminal()) &&
                    !startDrafts.overview.local[0]() &&
                    !terminals.savedModel(
                      singleTerminal()?.agent?.role_id ?? "",
                    ).local
                  }
                >
                  <AgentLimits
                    controls={terminals}
                    terminal={singleTerminal()}
                    selection={singleStart?.()}
                  />
                </Show>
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
          places={taskPlaces}
          agentsLive={
            terminals && roster && roleAdoption ? (
              <CoreRoster
                controls={terminals}
                roster={roster}
                open={
                  props.active && tabs.selected() === "agents" && rolesOpen()
                }
                sandbox={props.project.sandbox}
                adoption={roleAdoption}
                onOpen={openTerminal}
                adding={adding()}
                onAdd={addRole}
                onClose={closeRoleForm}
                onAddPm={addPm}
                taskOf={(roleId) => roleTask(team.settled(), roleId)}
              />
            ) : undefined
          }
          agentsLaunch={
            terminals ? (
              <Show
                when={
                  terminals.roleAvailable() &&
                  !terminals.roleTab() &&
                  !adding() &&
                  !waitingPm()
                }
              >
                <StartForm
                  controls={terminals}
                  open={
                    props.active && tabs.selected() === "agents" && rolesOpen()
                  }
                  onTerminals={openTerminalsFromStart}
                  onStarted={openTerminalsFromStart}
                  draft={startDrafts.agents}
                />
              </Show>
            ) : undefined
          }
        />
        <Show when={terminals}>
          {(terminalControls) => (
            <TabSlot tab="terminals" tabs={tabs}>
              <ProjectTerminals
                controls={terminalControls()}
                open={terminalsOpen()}
                sandbox={props.project.sandbox}
                taskOf={(roleId) => roleTask(team.settled(), roleId)}
                letterNameOf={(id) => team.settled()?.partyName(id)}
                letterTaskKey={(id) => letterTaskKeys().get(id)}
                openLetterTask={links.onTask}
                places={rolePlaces}
                single={single()}
                agentEntry={() => (
                  <Show
                    when={
                      single() &&
                      terminalControls().roleAvailable() &&
                      canStartFromTerminals()
                    }
                  >
                    <Show
                      when={waitingSingle()}
                      fallback={
                        <AgentIdle
                          controls={terminalControls()}
                          open={terminalsOpen()}
                          client={singleClient()}
                          picked={chosenSingleClient()}
                          selection={singleStart?.()}
                          onClient={setSingleClient}
                          draft={startDrafts.terminals}
                          compact
                        />
                      }
                    >
                      {(role) => (
                        <SavedSingleAgent
                          controls={terminalControls()}
                          open={terminalsOpen()}
                          role={role()}
                        />
                      )}
                    </Show>
                  </Show>
                )}
                standaloneAction={(terminal, client) => {
                  if (!roleAdoption) return;
                  const adoption = roleAdoption.forTerminal(
                    terminal,
                    client,
                    (_button, defaults) => {
                      terminalControls().action.clear();
                      setOpeningFromTerminals({ defaults });
                    },
                  );
                  return (
                    <Show when={canAddRole()}>
                      <Show when={adoption.visible()}>
                        <button
                          type="button"
                          class="terminal-adopt ov-button"
                          disabled={
                            Boolean(adding()) ||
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
                          {adoption.label()}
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
                        title={strings.team.roster.add}
                        aria-label={strings.team.roster.add}
                        disabled={
                          terminalControls().busy() || roleAdoption?.checking()
                        }
                        onClick={openAddRole}
                      >
                        <UsersIcon />
                        <span>{strings.team.roster.add}</span>
                      </button>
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
            editorFolder={
              projectEditorFolder() &&
              (selectedCheckout()?.path ?? projectEditorFolder())
            }
            folders={codeFolders()}
            checkout={selectedCheckout()?.id ?? ""}
            selectCheckout={setCodeFolder}
            worktree={codeWorktree()}
            selectTaskFolder={selectTaskFolder}
          />
        </TabSlot>
        <TabSlot tab="worktree" tabs={tabs}>
          {core && terminals ? (
            <CoreWorktreeTab
              core={core}
              project={props.project}
              open={props.active && tabs.selected() === "worktree"}
              tasks={folderTaskRead()}
              links={{
                terminal: showTerminal,
                task: links.onTask,
                folder: showFolder,
              }}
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
