// The palette's live context (ADE-281): the app's projects, roles, sections
// and settings as the registry reads them, and the moves that take the owner
// to an action's place. Each field is read when the palette asks, so the
// rows follow the core.
import { createSignal, onSettled } from "solid-js";
import type { ActionContext, FoundItem, RoleItem } from "../../actions/context";
import {
  focusWhen,
  projectHosts,
  roleHosts,
  terminalsHosts,
  visits,
} from "../../actions/hosts";
import { readRecent, remember, writeRecent } from "../../actions/recent";
import type {
  ActionId,
  ActionState,
  Platform,
  RoleActionId,
  Surface,
  Target,
} from "../../actions/types";
import { teamClientIcon } from "../../clients/marks";
import { unfinished } from "../../core/handover";
import { roleStateLabel } from "../../core/RoleTabHeader";
import { settingText, settingsRegistry } from "../../core/settings-registry";
import {
  singleAgentMode,
  type Project,
  type ProjectsSource,
} from "../../data/projects-source";
import { desktopWindow } from "../../desktop";
import { isRendered } from "../../format";
import { hasDemoMeetings } from "../../meetings/demo";
import type { Navigation } from "../../navigation";
import { strings } from "../../strings";
import { agentStateText } from "../../team/parts";
import { projectTabRegistry } from "../../team/ProjectTabs";
import type { TeamSource } from "../../team/team-source";
import type { Agent } from "../../team/team-source";
import {
  agentClients,
  agents,
  terminalAgent,
  type AgentProgram,
} from "../../terminal/agents";
import {
  keptStartsOf,
  readStarts,
  startHint,
  type StartEntry,
} from "../../accounts/StartAccounts";
import { readRegistry } from "../../registry";
import { foundOf } from "../../actions/registry";
import { createRemoteSearch } from "./remote";
import type { WizardNav } from "../../wizard/wizard-nav";
import { settingsHref, type Sections } from "../section-list";
import { developerMode } from "../developer";
import { sectionTitle, shownSettingsSections } from "../Settings";

/** Settings whose page needs the computer's core to show them. */
const coreSettings = new Set([
  "skip_folder_trust",
  "start_at_login",
  "close_behavior",
]);
const corePages = new Set(["accounts", "notifications", "access", "folder"]);

const controls =
  'input, select, textarea, button, [role="combobox"], [role="switch"]';

/** The text that names a control: its label, aria-label or its own text. */
function controlName(element: HTMLElement): string {
  const labelled = element.getAttribute("aria-labelledby");
  const parts = [
    element.getAttribute("aria-label") ?? "",
    ...(labelled
      ? labelled
          .split(/\s+/)
          .map((id) => document.getElementById(id)?.textContent ?? "")
      : []),
    ...("labels" in element && element.labels instanceof NodeList
      ? [...element.labels].map((label) => label.textContent ?? "")
      : []),
    element.closest("label")?.textContent ?? "",
    element.tagName === "BUTTON" ? (element.textContent ?? "") : "",
  ];
  return parts.join(" ").toLocaleLowerCase();
}

/** The first control inside `within` that a label names, else its heading. */
function settingControl(
  within: HTMLElement | null,
  label: string,
): HTMLElement | null {
  if (!within) return null;
  const wanted = label.toLocaleLowerCase();
  const found = [...within.querySelectorAll<HTMLElement>(controls)].find(
    (element) => isRendered(element) && controlName(element).includes(wanted),
  );
  if (found) return found;
  const heading = within.querySelector<HTMLElement>("h3, h2");
  if (heading) heading.tabIndex = -1;
  return heading;
}

/** The project page on screen. */
const activePage = () =>
  [...document.querySelectorAll<HTMLElement>(".project-page")].find(
    isRendered,
  ) ?? null;

export function createPaletteContext(deps: {
  surface: Surface;
  platform: Platform;
  navigation: Navigation;
  sections: Sections;
  source: ProjectsSource;
  team: TeamSource;
  wizard: () => WizardNav | null;
  /** «Новый проект» as the app starts it; null where it has no meaning. */
  newProject: () => { label: string; ready: boolean; run(): void } | null;
  /**
   * The developer tools: `tools` where the build has them, `shown` while
   * demo data is on screen (Settings.tsx).
   */
  developer: { tools: boolean; shown: boolean };
}) {
  const { navigation, sections, source } = deps;
  const core = source.core;
  const [projects, setProjects] = createSignal<readonly Project[]>([]);
  const [demoTeams, setDemoTeams] = createSignal<
    ReadonlyMap<string, readonly Agent[]>
  >(new Map());
  const [recent, setRecent] = createSignal(readRecent());

  // Review B2: a project whose «Терминалы» are not on screen reads what a
  // new tab of each client gets, as the tab's start list does, once per
  // opening of the palette; a client that is not installed is not offered.
  // A read of this opening comes before the answer the tab kept.
  const [starts, setStarts] = createSignal<
    ReadonlyMap<string, readonly StartEntry[] | "reading">
  >(new Map());
  const readLaunch = (projectId: string) => {
    const accounts = core?.accounts();
    if (!accounts || starts().has(projectId)) return;
    setStarts((known) => new Map(known).set(projectId, "reading"));
    void readStarts(accounts, projectId, agentClients).then((entries) =>
      setStarts((known) => new Map(known).set(projectId, entries)),
    );
  };
  const launchState = (
    projectId: string,
    program: AgentProgram,
  ): ActionState => {
    // A mounted tab that is not shown has not read its start list.
    const host = terminalsHosts.get(projectId);
    if (host?.visible()) return host.launchState(program);
    const accounts = core?.accounts();
    if (!accounts) return { kind: "ready" };
    // The tab's answer from an earlier visit counts while the accounts hold.
    // A client it found missing may have been installed outside the app
    // since (review B5), so that answer shows at once and is asked again.
    const fresh = starts().get(projectId);
    const kept = keptStartsOf(accounts, projectId);
    const missing = kept?.some((entry) => entry.start.kind === "notInstalled");
    if (fresh === undefined && (!kept || missing))
      queueMicrotask(() => readLaunch(projectId));
    const known =
      fresh !== undefined && fresh !== "reading" ? fresh : (kept ?? fresh);
    if (known === undefined || known === "reading")
      return { kind: "busy", reason: strings.actions.reasons.checkingClient };
    const client = agents[program].client;
    const start = known.find((entry) => entry.client === client)?.start;
    if (!start) return { kind: "ready" };
    return start.kind === "notInstalled"
      ? { kind: "unavailable", reason: startHint(client, start) }
      : { kind: "ready", detail: startHint(client, start) };
  };

  /** Reads the projects again, and the demo's teams; the palette asks on open. */
  const refresh = () => {
    setStarts(new Map());
    source.listProjects().then(
      (list) => {
        setProjects(list);
        if (core) return;
        void Promise.all(
          list.map(async (project) => {
            const team = await deps.team.getTeam(project.id).catch(() => null);
            return [project.id, team?.agents ?? []] as const;
          }),
        ).then((teams) => setDemoTeams(new Map(teams)));
      },
      () => undefined,
    );
  };
  onSettled(() => refresh());

  const remote = createRemoteSearch(() => core);
  /** A message outside a task, shown on its own (review B6). */
  const [shownMail, setShownMail] = createSignal<FoundItem | null>(null);

  const record = (id: ActionId, target: Target, seen?: FoundItem) => {
    if (id === "palette.clearRecent") return;
    // A found task or message is named by the query's answer, which is gone
    // when the palette opens again, so «Недавние» keeps a copy of the item.
    const item =
      seen ??
      (target.kind === "task"
        ? foundOf(ctx, "task", target.taskId)
        : target.kind === "mail"
          ? foundOf(ctx, "mail", target.mailId)
          : undefined);
    if ((target.kind === "task" || target.kind === "mail") && !item) return;
    const next = remember(recent(), {
      id,
      target,
      at: Date.now(),
      ...(item ? { item } : {}),
    });
    setRecent(next);
    writeRecent(next);
  };

  const single = (project: Project) => singleAgentMode(project, Boolean(core));

  // The tabs the project's page shows (ProjectPage.tsx).
  const projectTabs = (project: Project) => {
    const meetings =
      !project.sandbox &&
      (core ? desktopWindow() !== null : hasDemoMeetings(project.id));
    const shown = readRegistry("project-tabs", projectTabRegistry).filter(
      (tab) =>
        !(single(project) && tab.id === "agents") &&
        !(!core && tab.id === "terminals") &&
        !(!meetings && tab.id === "meetings"),
    );
    return shown.map((tab) => ({
      id: tab.id,
      title: strings.projectTabs.tabs[tab.titleKey],
    }));
  };

  /**
   * The agents the core found for the query that the roster has not given
   * (review B7): its key matched, or the roles topic has no snapshot yet.
   */
  const foundRoles = (local: readonly RoleItem[]): RoleItem[] => {
    const known = new Set(local.map((role) => role.roleId));
    return remote.found().items.flatMap((item): RoleItem[] => {
      const project = projectOf(item.projectId);
      if (item.kind !== "role" || !project || known.has(item.id)) return [];
      const waiting = item.state === "never_started";
      const states: Partial<Record<string, string>> =
        strings.terminal.role.state;
      return [
        {
          projectId: project.id,
          roleId: item.id,
          title: item.title,
          client: null,
          state: waiting
            ? strings.team.roster.live.waiting
            : (states[item.state ?? ""] ?? strings.terminal.role.state.unknown),
          ...(waiting ? { waiting: true as const } : {}),
          sandbox: project.sandbox,
        },
      ];
    });
  };

  const coreRoles = (project: Project): RoleItem[] => {
    if (!core) return [];
    const live = core.liveRoles?.(project.id) ?? [];
    const tabs = core
      .terminals(project.id)
      .filter((terminal) => terminal.agent && terminal.state !== "closed");
    const started = new Set(tabs.map((terminal) => terminal.agent?.role_id));
    const handover = (roleId: string) => {
      const record = live.find((role) => role.id === roleId)?.handover;
      return record && unfinished(record) ? true : undefined;
    };
    return [
      ...tabs.map((terminal): RoleItem => {
        const agent = terminal.agent!;
        return {
          projectId: project.id,
          roleId: agent.role_id,
          title: terminal.title,
          client: agent.client,
          state: roleStateLabel(terminal),
          terminal,
          sandbox: project.sandbox,
          managed: agent.notes.includes("managed_dialogue") ? true : undefined,
          handingOver: handover(agent.role_id),
        };
      }),
      ...live
        .filter(
          (role) =>
            role.state === "never_started" &&
            !role.terminal_id &&
            role.removed_at === null &&
            !started.has(role.id),
        )
        .map((role): RoleItem => ({
          projectId: project.id,
          roleId: role.id,
          title: role.title,
          client: role.client,
          state: strings.team.roster.live.waiting,
          waiting: true,
          sandbox: project.sandbox,
        })),
    ];
  };

  const demoRoles = (project: Project): RoleItem[] =>
    (demoTeams().get(project.id) ?? []).map((agent) => ({
      projectId: project.id,
      roleId: agent.id,
      title: agent.name,
      client: teamClientIcon[agent.client],
      state: agentStateText(agent),
      demo: true,
    }));

  const placeProject = () =>
    sections.section() === "projects" && !deps.wizard()?.step()
      ? navigation.projectId()
      : null;

  const pages = () =>
    shownSettingsSections({
      developer:
        deps.developer.tools && (deps.developer.shown || developerMode()),
      core: Boolean(core),
      developerShown: deps.developer.shown,
      control: source.control !== undefined,
    });

  const openProject = (projectId: string, tab?: string) => {
    sections.open("projects");
    if (navigation.projectId() === projectId) {
      if (tab) {
        navigation.selectTab(projectId, tab);
        focusWhen(() =>
          activePage()?.querySelector<HTMLElement>(
            '[role="tab"][aria-selected="true"]',
          ),
        );
      }
      return;
    }
    deps.wizard()?.dismiss();
    navigation.open(projectId, tab);
  };

  /** «Настройки» at `page`, as its own links open it. */
  const goToPage = (page: string) => {
    const href = settingsHref(page);
    if (location.pathname + location.search !== href) {
      history.pushState(null, "", href);
      window.dispatchEvent(new PopStateEvent("popstate"));
    }
    return () =>
      document.querySelector<HTMLElement>(
        `.settings-content[data-settings-open="${CSS.escape(page)}"]`,
      );
  };
  const openPage = (page: string) => {
    const content = goToPage(page);
    focusWhen(() => {
      const title = content()?.querySelector<HTMLElement>("h3");
      if (title) title.tabIndex = -1;
      return title;
    });
  };

  const projectOf = (projectId: string) =>
    projects().find((project) => project.id === projectId);

  const roleAction = (projectId: string, roleId: string, id: RoleActionId) => {
    const project = projectOf(projectId);
    const terminalId = core
      ?.terminals(projectId)
      .find((terminal) => terminal.agent?.role_id === roleId)?.id;
    if (project && single(project)) openProject(projectId, "overview");
    else {
      openProject(projectId, "terminals");
      if (terminalId)
        terminalsHosts.whenShown(projectId, (host) =>
          host.showTerminal(terminalId),
        );
    }
    roleHosts.whenShown(roleId, (host) => {
      // The header says why it cannot now, beside the button.
      if (host.state(id)?.kind === "ready") host.run(id);
    });
  };

  const openTask = (projectId: string, taskKey: string, messageId?: string) => {
    openProject(projectId, "tasks");
    projectHosts.whenShown(projectId, (host) =>
      host.openTask(taskKey, messageId),
    );
  };

  const terminalsThen = (
    projectId: string,
    then: (host: NonNullable<ReturnType<typeof terminalsHosts.get>>) => void,
  ) => {
    openProject(projectId, "terminals");
    terminalsHosts.whenShown(projectId, then);
  };

  const ctx: ActionContext = {
    surface: deps.surface,
    platform: deps.platform,
    core: Boolean(core),
    get connected() {
      return core ? core.connection().state === "live" : true;
    },
    get sections() {
      return sections.entries.map((entry) => ({
        id: entry.id,
        title: strings.shell.sections[entry.titleKey],
      }));
    },
    get pages() {
      return pages().map((page) => ({ id: page, title: sectionTitle(page) }));
    },
    get settings() {
      const shown: readonly string[] = pages();
      return settingsRegistry.flatMap((setting) => {
        const page = setting.scope === "app" ? setting.section : null;
        if (page !== null && !shown.includes(page)) return [];
        if (
          setting.id === "developer_mode" &&
          (!deps.developer.tools || deps.developer.shown)
        )
          return [];
        return [
          {
            id: setting.id,
            label: settingText(setting.id, "label"),
            page,
            needsCore:
              coreSettings.has(setting.id) ||
              (page !== null && corePages.has(page)),
          },
        ];
      });
    },
    get projects() {
      return projects().map((project) => ({
        id: project.id,
        name: project.name,
        sandbox: project.sandbox === true,
        ok: project.state === "ok",
        single: single(project),
        tabs: projectTabs(project),
      }));
    },
    get roles() {
      const local = projects().flatMap((project) =>
        core ? coreRoles(project) : demoRoles(project),
      );
      return [...local, ...foundRoles(local)];
    },
    get terminals() {
      if (!core) return [];
      return projects().flatMap((project) =>
        core
          .terminals(project.id)
          .filter(
            (terminal) =>
              !terminal.agent &&
              terminal.state !== "closed" &&
              !(
                terminalAgent(terminal) &&
                terminal.generation === 1 &&
                (terminal.state === "starting" ||
                  terminal.exit?.reason === "spawn_failed")
              ),
          )
          .map((terminal) => ({
            projectId: project.id,
            id: terminal.id,
            title: terminal.title,
            state: terminal.state,
          })),
      );
    },
    get place() {
      const projectId = placeProject();
      const tab = projectId ? navigation.tab(projectId) : null;
      const host = projectId ? terminalsHosts.get(projectId) : undefined;
      const project = projectId ? projectOf(projectId) : undefined;
      const current =
        tab === "terminals"
          ? host?.current()
          : tab === "overview" && project && single(project)
            ? host?.roleTab()
            : undefined;
      return {
        section: sections.section(),
        projectId,
        tab,
        roleId: current?.agent?.role_id ?? null,
        terminalId: current && !current.agent ? current.id : null,
      };
    },
    get newProject() {
      const offer = deps.newProject();
      return offer ? { label: offer.label, ready: offer.ready } : null;
    },
    get sandbox() {
      if (!core?.sandboxAvailable()) return null;
      return { exists: projects().some((project) => project.sandbox) };
    },
    get notices() {
      return core ? core.restoreSummary().length : null;
    },
    // The project page's controls, which its roster and terminals share.
    busy: (projectId) =>
      (projectHosts.get(projectId) ?? terminalsHosts.get(projectId))?.busy() ??
      false,
    launch: launchState,
    roleHeader: (roleId, id) => roleHosts.get(roleId)?.state(id),
    roleSet: (roleId) => {
      const control = source.control?.();
      return (
        control?.offered === true && control.actions.role(roleId) !== undefined
      );
    },
    get recent() {
      return recent();
    },
    get found() {
      return remote.found();
    },
    get kept() {
      return recent().flatMap((entry) => entry.item ?? []);
    },
    do: {
      openSection(section) {
        const entry = sections.entries.find((each) => each.id === section);
        if (entry) sections.open(entry.id);
      },
      openPage,
      openSetting(setting, projectId) {
        const label = settingText(setting, "label");
        if (projectId) {
          openProject(projectId, "settings");
          focusWhen(() =>
            settingControl(
              activePage()?.querySelector<HTMLElement>(
                ".project-panel-settings",
              ) ?? null,
              label,
            ),
          );
          return;
        }
        const page = settingsRegistry.find(
          (each) => each.id === setting,
        )?.section;
        if (!page) return;
        const content = goToPage(page);
        focusWhen(() => settingControl(content(), label));
      },
      openProject,
      openRole(projectId, roleId, view) {
        if (view) {
          roleAction(
            projectId,
            roleId,
            view === "dialogue" ? "role.dialogue" : "role.terminal",
          );
          return;
        }
        openProject(projectId);
        projectHosts.whenShown(projectId, (host) => host.openRole(roleId));
      },
      roleAction,
      openTask,
      openMail(item) {
        // In its task's thread; a message outside a task has no thread, so
        // it shows on its own.
        if (item.taskKey) openTask(item.projectId, item.taskKey, item.id);
        else setShownMail(item);
      },
      startRole(projectId, roleId) {
        openProject(projectId);
        projectHosts.whenShown(projectId, (host) => host.startRole(roleId));
      },
      newProject: () => deps.newProject()?.run(),
      sandbox() {
        sections.open("projects");
        const find = () =>
          document.querySelector<HTMLElement>(
            '[data-action="project.sandbox"]',
          );
        // On a phone the list is hidden behind an open project.
        if (navigation.projectId()) {
          const button = find();
          if (!button || !isRendered(button)) navigation.back();
        }
        focusWhen(find);
      },
      removeProject(projectId) {
        openProject(projectId, "settings");
        focusWhen(() =>
          activePage()?.querySelector<HTMLElement>(
            '[data-action="project.remove"]',
          ),
        );
      },
      newTerminal: (projectId) =>
        terminalsThen(projectId, (host) => host.newTerminal()),
      launch: (projectId, program) =>
        terminalsThen(projectId, (host) => host.launch(program)),
      respawn: (projectId, terminalId) =>
        terminalsThen(projectId, (host) => {
          host.showTerminal(terminalId);
          host.respawn(terminalId);
        }),
      closeTerminal: (projectId, terminalId) =>
        terminalsThen(projectId, (host) => {
          host.showTerminal(terminalId);
          host.close(terminalId);
        }),
      addAccount: () => openPage("accounts"),
      notices() {
        document
          .querySelector<HTMLDialogElement>("dialog.restore-notices")
          ?.showModal();
      },
      clearRecent() {
        setRecent([]);
        writeRecent([]);
      },
    },
  };

  /**
   * A project opened anywhere in the app. A choice in the palette that
   * opened it a moment ago stays first.
   */
  const recordVisit = (projectId: string) => {
    const top = recent()[0];
    if (
      top &&
      "projectId" in top.target &&
      top.target.projectId === projectId &&
      Date.now() - top.at < 2000
    )
      return;
    record("project.open", { kind: "project", projectId });
  };
  // A task opened on its board or from a link.
  visits.task = (item) =>
    record(
      "task.open",
      { kind: "task", projectId: item.projectId, taskId: item.id },
      item,
    );

  return {
    ctx,
    record,
    recordVisit,
    refresh,
    query: remote.ask,
    mail: { shown: shownMail, close: () => setShownMail(null) },
  };
}
