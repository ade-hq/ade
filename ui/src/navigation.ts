// Which project is open lives in the address (`?project=<id>`), so a reload,
// the browser's back and the phone's back gesture all agree with the screen.
// History holds at most one project entry above the list: opening a project
// from another project replaces the entry, so "back" always returns to the list.
import { createSignal, onSettled, type Accessor } from "solid-js";
import { noteMove } from "./actions/arrival";
import { withoutWizard } from "./wizard/wizard-nav";

const projectParam = "project";
/** The project tab's parameter, as `ProjectTabs` reads it. */
const tabParam = "tab";
const openedMark = "adeOpenedProject";

function readRoute() {
  const params = new URLSearchParams(location.search);
  const tab = params.get(tabParam) || "overview";
  return {
    id: params.get(projectParam) || null,
    // ADE-73: the terminals left «Worktree» for «Терминалы». An address that
    // names a terminal there (the core's notification link) opens them.
    tab: tab === "worktree" && params.has("terminal") ? "terminals" : tab,
  };
}

function writeTab(url: URL, tab: string) {
  if (tab === "overview") url.searchParams.delete(tabParam);
  else url.searchParams.set(tabParam, tab);
  // ADE-73: the terminal a link named belongs to «Терминалы»; another tab
  // drops it, so a reload keeps the tab chosen (`readRoute` reads an address
  // naming a terminal as «Терминалы»).
  if (tab !== "terminals") url.searchParams.delete("terminal");
}

function projectUrl(projectId: string, tab: string): URL {
  const url = withoutWizard(new URL(location.href));
  url.searchParams.set(projectParam, projectId);
  writeTab(url, tab);
  url.hash = "";
  return url;
}

function openedHere(state: unknown): boolean {
  return typeof state === "object" && state !== null && openedMark in state;
}

export interface Navigation {
  projectId: Accessor<string | null>;
  tab(projectId: string): string;
  selectTab(projectId: string, tab: string): void;
  /** Link target for a project, so it can be opened in a new tab or copied. */
  href(projectId: string, tab?: string): string;
  open(projectId: string, tab?: string): void;
  back(): void;
}

export function createNavigation(onLeave: (id: string) => void): Navigation {
  const initial = readRoute();
  const [projectId, setProjectId] = createSignal(initial.id);
  const [tabs, setTabs] = createSignal(
    new Map(initial.id ? [[initial.id, initial.tab]] : []),
  );
  const tabFor = (id: string) => tabs().get(id) ?? "overview";
  const rememberTab = (id: string, tab: string) => {
    if (tabFor(id) !== tab) setTabs((saved) => new Map(saved).set(id, tab));
  };

  onSettled(() => {
    const sync = () => {
      const { id, tab } = readRoute();
      const previous = projectId();
      if (previous && previous !== id) onLeave(previous);
      if (id) rememberTab(id, tab);
      setProjectId(id);
    };
    window.addEventListener("popstate", sync);
    return () => window.removeEventListener("popstate", sync);
  });

  return {
    projectId,
    tab: tabFor,
    selectTab(id, tab) {
      if (readRoute().id !== id) return;
      const url = new URL(location.href);
      writeTab(url, tab);
      if (url.href !== location.href) {
        history.replaceState(history.state, "", url);
        noteMove();
      }
      rememberTab(id, tab);
    },
    href(id, tab) {
      const url = projectUrl(id, tab ?? tabFor(id));
      return url.pathname + url.search;
    },
    open(id, tab) {
      const current = readRoute().id;
      if (current === id) return;
      if (current) onLeave(current);
      const nextTab = tab ?? tabFor(id);
      const url = projectUrl(id, nextTab);
      if (current && openedHere(history.state)) {
        history.replaceState(history.state, "", url);
      } else {
        history.pushState({ [openedMark]: true }, "", url);
      }
      rememberTab(id, nextTab);
      setProjectId(id);
      noteMove();
    },
    back() {
      noteMove();
      if (openedHere(history.state)) {
        // popstate brings the list back.
        history.back();
        return;
      }
      const url = new URL(location.href);
      const current = projectId();
      if (current) onLeave(current);
      url.searchParams.delete(projectParam);
      url.searchParams.delete(tabParam);
      history.replaceState(null, "", url);
      setProjectId(null);
    },
  };
}
