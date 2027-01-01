import { isTauri } from "@tauri-apps/api/core";
import {
  Errored,
  For,
  Loading,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  lazy,
  onCleanup,
  onSettled,
  untrack,
  useContext,
} from "solid-js";
import { ConsentRouteProvider } from "./actions/consent-route";
import { FullLimitConfirmationProvider } from "./core/FullLimitConfirmation";
import { ReadWaitingMailProvider } from "./core/ReadWaitingMail";
import { accountKeySettingsHref } from "./accounts/settings-link";
import { DemoDataSwitch } from "./components/DemoDataSwitch";
import { tellDesktopMenu, watchDesktopMenu } from "./core/desktop-menu";
import {
  clearPage,
  showDockBadge,
  watchDesktopOpens,
} from "./core/desktop-opens";
import { DesktopWindowClose } from "./core/DesktopWindowClose";
import { CoreStatus } from "./core/CoreStatus";
import { DailyBackupRecovery, DailyBackupsContext } from "./core/DailyBackups";
import { createDailyBackups } from "./core/daily-backups";
import { dailyBackupsText } from "./core/daily-backups-copy";
import { StoreDiagnostics } from "./core/StoreDiagnostics";
import { storeDiagnosticsText } from "./core/store-diagnostics-strings";
import { syncPreferences } from "./core/settings-preferences";
import { CreateSandbox } from "./core/SettingsPanel";
import { BackButton, ProjectPage } from "./components/ProjectPage";
import { ProjectMemoryOffer } from "./core/MemoryDiscovery";
import { ProjectsRail } from "./components/ProjectsRail";
import type { DataChoice } from "./data/source-choice";
import { ProjectsSourceContext } from "./data/projects-source";
import { isRendered } from "./format";
import { terminalsHosts } from "./actions/hosts";
import { createNavigation, type Navigation } from "./navigation";
import { newTerminalHere } from "./actions/registry";
import { arriving, cancelArrival, focusQuietly } from "./actions/arrival";
import { dialogKeepsKeys } from "./actions/dialog-keys";
import { detectPlatform, shortcutOf } from "./actions/keys";
import type { ShortcutId, Surface } from "./actions/types";
import { desktopWindow } from "./desktop";
import { createPaletteContext } from "./shell/palette/live";
import { FoundMail } from "./shell/palette/FoundMail";
import { Palette } from "./shell/palette/Palette";
import { TeamSourceContext } from "./team/team-source";
import { NoticeProvider } from "./shell/notice";
import { SectionPage } from "./shell/SectionPage";
import { SectionsDrawer, SectionsRail } from "./shell/Sections";
import { keepPlace, returnToPlace } from "./shell/list-place";
import { projectScroller } from "./shell/project-scroller";
import { createSections, openInApp, type Section } from "./shell/section-list";
import { TopBar } from "./shell/TopBar";
import "./shell/shell.css";
import { language, strings } from "./strings";
import type { Common_ProjectCreation } from "./ipc/wire.generated";
import { chooseExisting, draft, startDraft } from "./wizard/draft";
import { NewProject } from "./wizard/NewProject";
import { createWizardNav, type WizardNav } from "./wizard/wizard-nav";
import { WaitingContext, createWaiting, tabOf } from "./waiting/waiting";
import type { WaitingOpeners } from "./waiting/WaitingRows";

const TerminalDemo = lazy(() => import("./terminal/demo"));

/**
 * After the open project changes, put focus where the eye goes when the
 * control that had it disappeared: the page title on opening, the project's
 * row in the list on going back. Focus that is still on screen stays.
 */
function settleFocus(next: string | null, previous: string | null) {
  const active = document.activeElement;
  if (active && active !== document.body && isRendered(active)) return;
  const row = previous
    ? document.querySelector<HTMLElement>(
        `[data-project-id="${CSS.escape(previous)}"]`,
      )
    : null;
  const target = next
    ? document.getElementById("project-title")
    : row && isRendered(row)
      ? row
      : document.getElementById("projects-heading");
  target?.focus({ preventScroll: next !== null });
}

/**
 * The skip link moves focus past the header to what the view shows first:
 * the project's title, or the Projects list. It focuses the target itself
 * instead of following `#id`, which would add a history entry.
 */
function skipTo(event: MouseEvent, targetId: string) {
  const target = document.getElementById(targetId);
  const element =
    target && isRendered(target) ? target : document.getElementById("main");
  if (!element) return;
  event.preventDefault();
  element.focus();
}

function NoProject(props: { title: string; text: string; onBack: () => void }) {
  return (
    <section class="no-project" aria-labelledby="no-project-title">
      <BackButton onBack={props.onBack} />
      <h2 id="no-project-title">{props.title}</h2>
      <p class="muted">{props.text}</p>
    </section>
  );
}

function Shell(props: {
  navigation: Navigation;
  /** «Новый проект», where the source offers it: the demo, or a core with `create_project`. */
  wizard: WizardNav | null;
  onNewProject?: () => void;
  /** Opens a creation the Projects list shows in the wizard. */
  onOpenCreation?: (creation: Common_ProjectCreation) => void;
}) {
  const source = useContext(ProjectsSourceContext);
  const projects = createMemo(() => source.listProjects());
  const selected = createMemo(() => {
    const id = props.navigation.projectId();
    return id
      ? (projects().find((project) => project.id === id) ?? null)
      : null;
  });

  const step = () => props.wizard?.step() ?? null;
  const visited = createMemo<ReadonlySet<string>>((previous = new Set()) => {
    const ids = new Set(
      projects()
        .filter((project) => previous.has(project.id))
        .map((project) => project.id),
    );
    const id = selected()?.id;
    if (id && !step()) ids.add(id);
    return ids;
  });
  const openProjects = () =>
    projects().filter((project) => visited().has(project.id));

  createEffect(
    () =>
      strings.documentTitle(
        step() ? strings.wizard.title : (selected()?.name ?? null),
      ),
    (title) => {
      document.title = title;
    },
  );

  return (
    <>
      <ProjectsRail
        projects={projects()}
        selectedId={step() ? null : (selected()?.id ?? null)}
        href={props.navigation.href}
        onOpen={(id) => {
          props.wizard?.dismiss();
          props.navigation.openFromRail(id);
        }}
        onNewProject={props.onNewProject}
        onOpenCreation={props.onOpenCreation}
        sandboxAction={
          source.core && (
            <CreateSandbox
              core={source.core}
              exists={projects().some((project) => project.sandbox)}
              onCreated={(id) => {
                props.wizard?.dismiss();
                // ADE-73: the sandbox's roles are on «Терминалы».
                props.navigation.open(id, "terminals");
              }}
            />
          )
        }
      />
      <div class="pane">
        <For each={openProjects()} keyed={(project) => project.id}>
          {(project) => {
            const id = project().id;
            const active = () => !step() && selected()?.id === id;
            // Keep the view and its draft fields alive. Only the active
            // article is attached to the document or starts live watchers.
            const page = (
              <ProjectPage
                project={project()}
                active={active()}
                navigation={props.navigation}
              />
            );
            return <Show when={active()}>{page}</Show>;
          }}
        </For>
        <Show
          when={
            step() && props.wizard ? { nav: props.wizard, step: step() } : null
          }
          fallback={
            <Show when={!selected()}>
              <NoProject
                onBack={props.navigation.back}
                title={
                  props.navigation.projectId()
                    ? strings.noProject.notFoundTitle
                    : projects().length > 0
                      ? strings.noProject.title
                      : strings.noProject.noneTitle
                }
                text={
                  props.navigation.projectId()
                    ? strings.noProject.notFoundText
                    : projects().length > 0
                      ? strings.noProject.text
                      : strings.noProject.noneText
                }
              />
            </Show>
          }
        >
          {(open) => (
            <NewProject
              nav={open().nav}
              step={open().step ?? "name"}
              projects={projects()}
              projectHref={props.navigation.href}
              onOpenProject={(id, tab) => {
                const nav = open().nav;
                nav.leave(() => props.navigation.open(id, tab));
              }}
            />
          )}
        </Show>
      </div>
    </>
  );
}

export function App(props: {
  demo: DataChoice | null;
  showDemoSwitch?: boolean;
  /** The paired phone's page, where the palette is a sheet (ADE-281). */
  surface?: Surface;
}) {
  onCleanup(cancelArrival);
  const projectScroll = new Map<string, number>();
  const navigation = createNavigation((id) => {
    if (document.getElementById("project-title")) {
      projectScroll.set(id, projectScroller()?.scrollTop ?? 0);
      // A native modal must leave the top layer before its project is detached.
      document
        .querySelector<HTMLDialogElement>(".project-page dialog[open]")
        ?.close();
    }
  });
  const source = useContext(ProjectsSourceContext);
  const team = useContext(TeamSourceContext);
  const core = source.core;
  const startupStore = () => core?.startupStore();
  const backups =
    core &&
    isTauri() &&
    (props.surface === undefined || props.surface === "window")
      ? createDailyBackups(
          () => core.terminalClient()?.welcome.core.instance_id,
        )
      : undefined;
  onSettled(() => {
    void untrack(() => backups?.check(true));
  });
  // Keep the recheck available during the core's connection backoff.
  const coreUnavailable = createMemo<boolean>(
    (previous: boolean = false): boolean => {
      const state = core?.connection().state;
      return (
        state !== "live" &&
        (previous || state === "failed" || startupStore()?.core === "degraded")
      );
    },
  );
  const backupStartupProblem = () => {
    // A healthy snapshot, including an empty one, retires the startup prompt.
    if (
      !backups ||
      !core ||
      core.cachedProjects() !== null ||
      !coreUnavailable()
    )
      return;
    return backups.startupProblem();
  };
  const dailyRecoveryShown = () =>
    Boolean(
      backups?.notice() ||
      backups?.activity() === "restore" ||
      backupStartupProblem(),
    );
  const dailyOffline = () =>
    !startupStore() &&
    core?.connection().state !== "live" &&
    dailyRecoveryShown();
  syncPreferences(core);
  const waiting = createWaiting(source);
  // Mac-3: what the left panel counts, on the Dock icon too.
  if (core) showDockBadge(waiting.total);
  // The wizard is a concept on demo data. On the real source it creates on a
  // core with `create_project` (projects.md); without it the source adds by path.
  const wizardNav =
    (props.demo && props.demo !== "core") || core ? createWizardNav() : null;
  const wizard = () =>
    wizardNav && (!core || core.creation()) ? wizardNav : null;
  const sections = createSections();
  const terminalDemo =
    Boolean(props.demo && props.demo !== "core") &&
    new URLSearchParams(location.search).get("terminal") === "demo";
  const [menuOpen, setMenuOpen] = createSignal(false);
  // Each press of Ctrl+K or the palette button asks the palette to open.
  const [paletteAsked, setPaletteAsked] = createSignal(0);
  const askPalette = () => setPaletteAsked((count) => count + 1);
  const menuId = createUniqueId();
  const paletteId = createUniqueId();
  const startWizard = () => {
    sections.open("projects");
    wizard()?.start();
    onSettled(() => document.getElementById("wizard-title")?.focus());
  };
  /** A creation from the Projects list: its steps, failure and actions. */
  const openCreation = (creation: Common_ProjectCreation) => {
    const nav = wizard();
    if (!nav) return;
    startDraft({
      title: creation.name,
      folder: creation.key,
      folderTyped: true,
      code: creation.kind === "folder" ? "existing" : "new",
      source: creation.kind === "folder" ? creation.path : "",
      mode: creation.agent_mode,
      creation: creation.id,
    });
    sections.open("projects");
    nav.start();
    nav.go("plan");
    onSettled(() => document.getElementById("wizard-title")?.focus());
  };
  const surface: Surface =
    props.surface ?? (desktopWindow() ? "window" : "browser");
  const platform = detectPlatform(navigator);
  /** «Новый проект»: the wizard, or the source's own way to add a folder. */
  const newProject = () => {
    if (terminalDemo) return null;
    const foldersOnly = Boolean(core && !core.creation());
    return {
      label: foldersOnly
        ? strings.core.newProject.title
        : strings.shell.palette.actions.newProject,
      foldersOnly,
      ready: wizard() !== null || core?.connection().state === "live",
      run(code?: "existing") {
        if (wizard()) {
          // A creation under way keeps its answers and shows its progress.
          if (code && !draft().creation)
            chooseExisting(core?.creation() && core.projectsRoot());
          startWizard();
          return;
        }
        sections.open("projects");
        onSettled(() =>
          document
            .querySelector<HTMLButtonElement>("[data-new-project]")
            ?.click(),
        );
      },
    };
  };
  const palette = createPaletteContext({
    surface,
    platform,
    navigation,
    sections,
    source,
    team,
    wizard,
    newProject,
    developer: {
      tools: Boolean(
        props.demo && (props.showDemoSwitch || props.demo !== "core"),
      ),
      shown: Boolean(props.demo && props.demo !== "core"),
    },
  });
  /** Where a row of «Обзор» leads. */
  const openWaiting: WaitingOpeners = {
    role: (projectId, roleId) => palette.ctx.do.openRole(projectId, roleId),
    task: (projectId, taskKey) => palette.ctx.do.openTask(projectId, taskKey),
    terminal(projectId, terminalId, reveal) {
      palette.ctx.do.openProject(projectId, "terminals");
      terminalsHosts.whenShown(projectId, (host) =>
        host.showTerminal(terminalId, undefined, reveal),
      );
    },
    letters(projectId, terminal) {
      palette.ctx.do.openProject(projectId, "terminals");
      terminalsHosts.whenShown(projectId, (host) => host.showLetters(terminal));
    },
    project: (projectId) => palette.ctx.do.openProject(projectId, "overview"),
  };
  watchDesktopOpens((address) =>
    clearPage(() => {
      const params = new URLSearchParams(address);
      const account = params.get("account_key");
      if (
        account &&
        params.get("section") === "settings" &&
        params.get("settings") === "accounts"
      ) {
        keepPlace();
        openInApp(accountKeySettingsHref(account));
        return;
      }
      const tab = tabOf(address);
      if (tab) {
        keepPlace();
        openWaiting.terminal(tab.projectId, tab.terminalId);
        return;
      }
      if (sections.section() !== "overview") keepPlace();
      sections.open("overview");
      // The section takes the focus as it opens; the row comes after it.
      onSettled(() => waiting.openRow(address));
    }),
  );
  // ADE-281: Ctrl+K (⌘K) opens the palette, Ctrl+, (⌘,) «Настройки»;
  // in the window Ctrl+Shift+T (⌘T) opens a terminal in the open project.
  // Mac-4: the application menu starts the same actions (platform.md 8).
  // `false` when another dialog keeps its keys and nothing ran.
  const runShortcut = (shortcut: ShortcutId): boolean => {
    // Another dialog keeps its keys; the palette's own chord closes it.
    if (dialogKeepsKeys()) return false;
    const open = document.querySelector<HTMLDialogElement>("dialog[open]");
    if (shortcut === "palette") {
      if (open) open.close();
      else askPalette();
      return true;
    }
    open?.close();
    if (shortcut === "settings") {
      sections.open("settings");
      return true;
    }
    newTerminalHere(palette.ctx)?.();
    return true;
  };
  watchDesktopMenu((shortcut) => void runShortcut(shortcut));
  tellDesktopMenu(platform, () => newTerminalHere(palette.ctx) !== undefined);
  onSettled(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const shortcut = shortcutOf(event, platform, surface);
      if (!shortcut || !runShortcut(shortcut)) return;
      event.preventDefault();
      event.stopPropagation();
    };
    window.addEventListener("keydown", onKey, { capture: true });
    return () =>
      window.removeEventListener("keydown", onKey, { capture: true });
  });
  const inProjects = () => sections.section() === "projects";
  const cachedProjects = createMemo(() => {
    if (!startupStore() && !dailyOffline()) return null;
    const projects = core?.cachedProjects();
    return projects?.length ? projects : null;
  });
  const sectionEntry = () =>
    sections.entries.find((entry) => entry.id === sections.section());

  createEffect(language, (value) => {
    document.documentElement.lang = value;
  });
  createEffect(
    () => {
      const entry = sectionEntry();
      if (terminalDemo)
        return strings.documentTitle(strings.terminal.demoTitle);
      if (entry && entry.id !== "projects")
        return strings.documentTitle(strings.shell.sections[entry.titleKey]);
    },
    (title) => {
      if (title) document.title = title;
    },
  );

  createEffect(
    () => navigation.projectId(),
    (next, previous) => {
      if (previous === undefined) return;
      settleFocus(next, previous);
      if (next === null) return;
      palette.recordVisit(next);
      // History traversal can restore document scroll after popstate.
      const frame = requestAnimationFrame(() => {
        const scroller = projectScroller();
        if (scroller && document.getElementById("project-title"))
          scroller.scrollTop = projectScroll.get(next) ?? 0;
      });
      return () => cancelAnimationFrame(frame);
    },
  );
  createEffect(
    () => sections.section(),
    (section, previous) => {
      if (previous === undefined || section === previous) return;
      if (returnToPlace()) return;
      // The section's own title, or the Projects heading on the way back;
      // on the palette's way to a project's tab, without a scroll.
      const target =
        section === "projects"
          ? (document.getElementById("project-title") ??
            document.getElementById("projects-heading"))
          : document.getElementById("section-title");
      if (target && isRendered(target)) focusQuietly(target);
    },
  );
  const wizardOpen = () => Boolean(wizard()?.step());
  // Leaving the wizard puts focus back on «Новый проект».
  createEffect(
    () => wizardOpen(),
    (open, before) => {
      if (before !== true || open || arriving()) return;
      const button = document.querySelector<HTMLElement>("[data-new-project]");
      if (button && isRendered(button)) button.focus();
    },
  );
  const skipTarget = () =>
    dailyRecoveryShown()
      ? "daily-recovery-title"
      : startupStore()
        ? "store-startup-title"
        : terminalDemo
          ? "terminal-title"
          : !inProjects()
            ? "section-title"
            : wizardOpen()
              ? "wizard-title"
              : navigation.projectId()
                ? "project-title"
                : "projects-heading";
  /** Section links keep the open project, so they change with it. */
  const sectionHref = (section: Section) => {
    navigation.projectId();
    return sections.href(section);
  };
  /**
   * The demo data switch and the demo terminal, in «Настройки». An entry
   * with neither (the paired phone) has no developer section to offer.
   */
  const developerTools = () =>
    props.demo && (props.showDemoSwitch || props.demo !== "core") ? (
      <>
        <Show when={props.showDemoSwitch && props.demo}>
          {(dataset) => <DemoDataSwitch current={dataset()} />}
        </Show>
        <Show when={props.demo !== "core"}>
          <a class="terminal-demo-link" href="?terminal=demo">
            {strings.terminal.demoTitle}
          </a>
        </Show>
      </>
    ) : undefined;
  const view = () =>
    !inProjects()
      ? "section"
      : navigation.projectId() || wizardOpen()
        ? "project"
        : "list";

  const renderShell = () => (
    <NoticeProvider>
      <div class="workspace" data-ui-ready data-view={view()}>
        <a
          class="skip-link"
          href={`#${skipTarget()}`}
          onClick={(event) => skipTo(event, skipTarget())}
        >
          {dailyRecoveryShown()
            ? dailyBackupsText().skip
            : terminalDemo
              ? strings.terminal.skip
              : !inProjects()
                ? strings.shell.skipToSection
                : navigation.projectId() || wizardOpen()
                  ? strings.skipToPage
                  : strings.skipToList}
        </a>
        <TopBar
          platform={platform}
          paletteId={paletteId}
          onPalette={askPalette}
          menuId={menuId}
          menuOpen={menuOpen()}
          onMenu={() => setMenuOpen(true)}
          demo={
            <>
              <CoreStatus />
              {/* The demo terminal's way back; its link is in «Настройки». */}
              <Show when={terminalDemo}>
                <a class="terminal-demo-link" href="./">
                  {strings.projects.heading}
                </a>
              </Show>
            </>
          }
        />
        <Palette
          id={paletteId}
          asked={paletteAsked()}
          ctx={palette.ctx}
          onShow={palette.show}
          onQuery={palette.query}
          record={palette.record}
        />
        <Show when={core}>
          {(actions) => (
            <FoundMail
              item={palette.mail.shown()}
              read={(projectId, id) => actions().mail(projectId, id)}
              onClose={palette.mail.close}
              onOpenAgent={(projectId, roleId) =>
                palette.ctx.do.openRole(projectId, roleId)
              }
              onOpenProject={(projectId) =>
                palette.ctx.do.openProject(projectId)
              }
            />
          )}
        </Show>
        <Show when={core}>
          {(actions) => <ProjectMemoryOffer core={actions()} />}
        </Show>
        <SectionsRail
          entries={sections.entries}
          current={sections.section()}
          href={sectionHref}
          onOpen={(section) => sections.open(section)}
        />
        <SectionsDrawer
          id={menuId}
          open={menuOpen()}
          onClose={() => setMenuOpen(false)}
          returnFocus={() =>
            document.querySelector<HTMLElement>(".topbar-menu")
          }
          entries={sections.entries}
          current={sections.section()}
          href={sectionHref}
          onOpen={(section) => sections.open(section)}
        />
        {/* One main landmark in every view: on the phone it holds whichever of
            the list and the page is shown, side by side it holds both. */}
        <main
          id="main"
          class="shell"
          tabindex="-1"
          data-store-startup={startupStore() || dailyOffline() ? "" : undefined}
          data-daily-offline={dailyOffline() ? "" : undefined}
        >
          {backups && (
            <DailyBackupRecovery
              backups={backups}
              startupProblem={backupStartupProblem()}
              navigation={`${sections.section()}:${navigation.projectId() ?? ""}`}
            />
          )}
          <Show
            when={startupStore() || dailyOffline()}
            fallback={
              <Errored
                fallback={(_error, reset) => (
                  <div class="load-error" role="alert">
                    <p>{strings.projects.loadFailed}</p>
                    <button type="button" onClick={() => reset()}>
                      {strings.projects.retry}
                    </button>
                  </div>
                )}
              >
                <Loading
                  fallback={
                    <p class="loading muted" role="status">
                      {strings.projects.loading}
                    </p>
                  }
                >
                  <Show
                    when={terminalDemo}
                    fallback={
                      <Show
                        when={inProjects()}
                        fallback={
                          <Show when={sectionEntry()}>
                            {(entry) => (
                              <SectionPage
                                entry={entry()}
                                open={openWaiting}
                                developer={developerTools()}
                                developerShown={Boolean(
                                  props.demo && props.demo !== "core",
                                )}
                              />
                            )}
                          </Show>
                        }
                      >
                        <Shell
                          navigation={navigation}
                          wizard={wizard()}
                          onNewProject={wizard() ? startWizard : undefined}
                          onOpenCreation={openCreation}
                        />
                      </Show>
                    }
                  >
                    <TerminalDemo />
                  </Show>
                </Loading>
              </Errored>
            }
          >
            <>
              <Show
                when={cachedProjects()}
                fallback={
                  <aside class="rail" aria-labelledby="projects-heading">
                    <div class="rail-heading">
                      <h2 id="projects-heading" tabindex="-1">
                        {strings.projects.heading}
                      </h2>
                    </div>
                    <p class="muted">
                      {storeDiagnosticsText().projectsUnavailable}
                    </p>
                  </aside>
                }
              >
                {(projects) => (
                  <ProjectsRail
                    projects={projects()}
                    selectedId={navigation.projectId()}
                    href={navigation.href}
                    onOpen={(id) => {
                      if (!inProjects()) sections.open("projects");
                      navigation.openFromRail(id);
                    }}
                  />
                )}
              </Show>
              <Show when={startupStore()}>
                {(status) => (
                  <StoreDiagnostics
                    status={status()}
                    retry={() => core?.retry()}
                  />
                )}
              </Show>
            </>
          </Show>
        </main>
      </div>
      <DesktopWindowClose />
    </NoticeProvider>
  );
  const consentRoute = () => {
    const project = navigation.projectId();
    return JSON.stringify([
      sections.section(),
      project,
      project && navigation.tab(project),
      project && navigation.agentSection(project),
      wizard()?.step(),
    ]);
  };
  const renderWaiting = () => (
    <WaitingContext value={waiting}>
      <ConsentRouteProvider route={consentRoute()}>
        <FullLimitConfirmationProvider>
          <ReadWaitingMailProvider
            client={() => source.core?.terminalClient()}
            accounts={() => source.core?.accounts()?.list()}
            reread={(client, tab) =>
              source.core?.rereadTerminal(client, tab.id, tab.project_id) ??
              Promise.resolve(false)
            }
          >
            {renderShell()}
          </ReadWaitingMailProvider>
        </FullLimitConfirmationProvider>
      </ConsentRouteProvider>
    </WaitingContext>
  );
  return backups ? (
    <DailyBackupsContext value={backups}>{renderWaiting()}</DailyBackupsContext>
  ) : (
    renderWaiting()
  );
}
