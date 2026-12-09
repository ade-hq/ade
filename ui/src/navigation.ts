// Which project is open lives in the address (`?project=<id>`), so a reload,
// the browser's back and the phone's back gesture all agree with the screen.
// History holds at most one project entry above the list: opening a project
// from another project replaces the entry, so "back" always returns to the list.
import { createSignal, onSettled, type Accessor } from "solid-js";
import { withoutWizard } from "./wizard/wizard-nav";

const projectParam = "project";
/** The project tab's parameter, as `ProjectTabs` reads it. */
const tabParam = "tab";
const openedMark = "adeOpenedProject";

function readProjectId(): string | null {
  return new URLSearchParams(location.search).get(projectParam) || null;
}

/**
 * The address of a project's page: the current one with `?project=<id>`,
 * on `tab` when one is named.
 */
function projectUrl(projectId: string, tab?: string): URL {
  const url = withoutWizard(new URL(location.href));
  url.searchParams.set(projectParam, projectId);
  if (tab) url.searchParams.set(tabParam, tab);
  url.hash = "";
  return url;
}

function openedHere(state: unknown): boolean {
  return typeof state === "object" && state !== null && openedMark in state;
}

export interface Navigation {
  projectId: Accessor<string | null>;
  /** Link target for a project, so it can be opened in a new tab or copied. */
  href(projectId: string, tab?: string): string;
  open(projectId: string, tab?: string): void;
  back(): void;
}

export function createNavigation(): Navigation {
  const [projectId, setProjectId] = createSignal<string | null>(
    readProjectId(),
  );

  onSettled(() => {
    const sync = () => setProjectId(readProjectId());
    window.addEventListener("popstate", sync);
    return () => window.removeEventListener("popstate", sync);
  });

  return {
    projectId,
    href(id, tab) {
      const url = projectUrl(id, tab);
      return url.pathname + url.search;
    },
    open(id, tab) {
      const current = readProjectId();
      if (current === id) return;
      const url = projectUrl(id, tab);
      if (current && openedHere(history.state)) {
        history.replaceState(history.state, "", url);
      } else {
        history.pushState({ [openedMark]: true }, "", url);
      }
      setProjectId(id);
    },
    back() {
      if (openedHere(history.state)) {
        // popstate brings the list back.
        history.back();
        return;
      }
      const url = new URL(location.href);
      url.searchParams.delete(projectParam);
      history.replaceState(null, "", url);
      setProjectId(null);
    },
  };
}
