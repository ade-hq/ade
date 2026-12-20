// How the overview's links open the project's other tabs. The tab bar and
// the «Задачи» and «Агенты» panels belong to card T (ADE-10c); a task or the
// PM opens through the team's own view state, so the tab shows that very view
// even when it held another one, and Back in that tab returns to its list.
import { onSettled } from "solid-js";
import { focusQuietly } from "../actions/arrival";
import type { ProjectTab, ProjectTabs } from "../team/ProjectTabs";
import type { TeamTarget } from "../team/TeamWork";
import { projectPm } from "./team-view";
import type { Team } from "../team/team-source";

export interface OverviewLinks {
  tabHref: (tab: ProjectTab) => string;
  onTab: (tab: ProjectTab) => void;
  /** Open the task a «Ждёт вас» row names. */
  onTask: (taskId: string) => void;
  /** Open the PM's view with its dialogue. */
  onDialog: (team: Team) => void;
  /** Put focus on a tab, as when the control that had it goes away. */
  focusTab: (tab: ProjectTab) => void;
}

function tabHref(tab: ProjectTab): string {
  const url = new URL(location.href);
  if (tab === "overview") url.searchParams.delete("tab");
  else url.searchParams.set("tab", tab);
  return `${url.pathname}${url.search}${url.hash}`;
}

export function createOverviewLinks(
  tabs: ProjectTabs,
  /** Opens a task or an agent in the team's tabs (`TeamPanels`' `onLink`). */
  openTeam: (target: TeamTarget) => void,
): OverviewLinks {
  /**
   * Select the tab and focus its view's title, or the tab without one; on
   * the palette's way to another tab, without a scroll (arrival.ts).
   */
  const open = (tab: ProjectTab) => {
    tabs.select(tab);
    onSettled(() => {
      const shown = document.getElementById(tabs.ids(tab).panel);
      const title = shown?.querySelector<HTMLElement>("[data-view-title]");
      focusQuietly(title ?? document.getElementById(tabs.ids(tab).tab));
    });
  };

  return {
    tabHref,
    onTab: open,
    onTask: (taskId) => openTeam({ kind: "task", id: taskId }),
    onDialog: (team) => {
      const pm = projectPm(team);
      if (pm) openTeam({ kind: "agent", id: pm.id });
      else open("agents");
    },
    focusTab: (tab) => document.getElementById(tabs.ids(tab).tab)?.focus(),
  };
}
