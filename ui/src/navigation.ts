// Which project is open lives in the address (`?project=<id>`), so a reload,
// the browser's back and the phone's back gesture all agree with the screen.
// History holds at most one project entry above the page a project was opened
// from, the list or another section: opening a project from another project
// replaces the entry, so "back" always returns to that page.
import { createSignal, onCleanup, onSettled, type Accessor } from "solid-js";
import { noteMove, traverseHistory } from "./actions/arrival";
import { watchProjectOpening } from "./project-opening-log";
import { keepPlace } from "./shell/list-place";
import { sectionUrl } from "./shell/section-list";
import { withoutWizard } from "./wizard/wizard-nav";

const projectParam = "project";
/** The project tab's parameter, as `ProjectTabs` reads it. */
const tabParam = "tab";
const agentSectionParam = "team";
/** Set on a project's entry: `true` above the list, `"section"` above another section. */
const openedMark = "adeOpenedProject";

export const ownerSections = ["proposals", "decisions", "status"] as const;
export type AgentSection = "roles" | (typeof ownerSections)[number];

type ProjectView = { tab: string; agentSection?: AgentSection };
const overview: ProjectView = { tab: "overview" };

function readRoute() {
  const params = new URLSearchParams(location.search);
  const tab = params.get(tabParam) || "overview";
  const section = params.get(agentSectionParam);
  const ownerSection = ownerSections.find((value) => value === section);
  const agentSection = section === "roles" ? "roles" : ownerSection;
  const view: ProjectView =
    tab === "team"
      ? { tab: "agents", agentSection: ownerSection ?? "proposals" }
      : {
          // Older terminal links named the Worktree tab.
          tab: tab === "worktree" && params.has("terminal") ? "terminals" : tab,
          agentSection: tab === "agents" ? agentSection : undefined,
        };
  return {
    id: params.get(projectParam) || null,
    view,
  };
}

function writeView(url: URL, { tab, agentSection }: ProjectView) {
  if (tab === "overview") url.searchParams.delete(tabParam);
  else url.searchParams.set(tabParam, tab);
  // ADE-73: the terminal a link named belongs to «Терминалы»; another tab
  // drops it, so a reload keeps the tab chosen (`readRoute` reads an address
  // naming a terminal as «Терминалы»).
  if (tab !== "terminals") url.searchParams.delete("terminal");
  if (tab === "agents" && agentSection)
    url.searchParams.set(agentSectionParam, agentSection);
  else url.searchParams.delete(agentSectionParam);
}

function projectUrl(
  projectId: string,
  view: ProjectView,
  from = new URL(location.href),
): URL {
  const url = withoutWizard(from);
  url.searchParams.set(projectParam, projectId);
  writeView(url, view);
  url.hash = "";
  return url;
}

function openedHere(state: unknown): boolean {
  return typeof state === "object" && state !== null && openedMark in state;
}

/** The entry before this one is the list of projects. */
function openedFromList(state: unknown): boolean {
  return openedHere(state) && Reflect.get(Object(state), openedMark) === true;
}

export interface Navigation {
  projectId: Accessor<string | null>;
  tab(projectId: string): string;
  agentSection(projectId: string): AgentSection | undefined;
  selectTab(projectId: string, tab: string, agentSection?: AgentSection): void;
  /** Link target for a project, so it can be opened in a new tab or copied. */
  href(projectId: string, tab?: string, agentSection?: AgentSection): string;
  open(projectId: string, tab?: string): void;
  openFromRail(projectId: string): void;
  /** Opens a project from another section, as one step of the history. */
  openFromSection(projectId: string, tab?: string): void;
  back(): void;
}

export function createNavigation(onLeave: (id: string) => void): Navigation {
  const initial = readRoute();
  const [projectId, setProjectId] = createSignal(initial.id);
  const [views, setViews] = createSignal(
    new Map(initial.id ? [[initial.id, initial.view]] : []),
  );
  const viewFor = (id: string) => views().get(id) ?? overview;
  const rememberView = (id: string, view: ProjectView) => {
    const previous = viewFor(id);
    if (
      previous.tab !== view.tab ||
      previous.agentSection !== view.agentSection
    )
      setViews((saved) => new Map(saved).set(id, view));
  };

  let cancelOpening: (() => void) | undefined;
  const stopOpening = () => {
    cancelOpening?.();
    cancelOpening = undefined;
  };
  onCleanup(stopOpening);

  const open = (id: string, tab?: string, fromRail = false) => {
    const current = readRoute().id;
    if (current === id) return;
    stopOpening();
    if (fromRail) cancelOpening = watchProjectOpening(id);
    if (current) onLeave(current);
    const view = tab ? { tab } : viewFor(id);
    const url = projectUrl(id, view);
    if (current && openedHere(history.state)) {
      history.replaceState(history.state, "", url);
    } else {
      history.pushState({ [openedMark]: true }, "", url);
    }
    rememberView(id, view);
    setProjectId(id);
    noteMove();
  };

  onSettled(() => {
    const sync = () => {
      stopOpening();
      const { id, view } = readRoute();
      const previous = projectId();
      if (previous && previous !== id) onLeave(previous);
      if (id) rememberView(id, view);
      setProjectId(id);
    };
    window.addEventListener("popstate", sync);
    return () => window.removeEventListener("popstate", sync);
  });

  return {
    projectId,
    tab: (id) => viewFor(id).tab,
    agentSection: (id) => viewFor(id).agentSection,
    selectTab(id, tab, agentSection) {
      if (readRoute().id !== id) return;
      const url = new URL(location.href);
      const view = { tab, agentSection };
      writeView(url, view);
      if (url.href !== location.href) {
        stopOpening();
        history.replaceState(history.state, "", url);
        noteMove();
      }
      rememberView(id, view);
    },
    href(id, tab, agentSection) {
      const url = projectUrl(id, tab ? { tab, agentSection } : viewFor(id));
      return url.pathname + url.search;
    },
    open,
    openFromRail(id) {
      open(id, undefined, true);
    },
    openFromSection(id, tab) {
      const view = tab ? { tab } : viewFor(id);
      keepPlace();
      history.pushState(
        { [openedMark]: "section" },
        "",
        projectUrl(id, view, sectionUrl("projects")),
      );
      // The section, the project and the wizard read the address again.
      window.dispatchEvent(new PopStateEvent("popstate"));
      noteMove();
    },
    back() {
      stopOpening();
      noteMove();
      if (openedFromList(history.state)) {
        // popstate brings the list back.
        traverseHistory(-1);
        return;
      }
      const url = new URL(location.href);
      const current = projectId();
      if (current) onLeave(current);
      url.searchParams.delete(projectParam);
      writeView(url, overview);
      history.replaceState(null, "", url);
      setProjectId(null);
    },
  };
}
