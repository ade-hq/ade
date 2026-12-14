// One project tab's panel around a block of ADE-10e (Код, Worktree, CI,
// Настройки); the tab bar and its ids belong to ProjectTabs (ADE-10c). The
// panel is a Tab stop of its own right after its tab, as ADE-10c's
// placeholder panels were (WAI-ARIA tabs).
import type { JSX } from "@solidjs/web";
import type { ProjectTab, ProjectTabs } from "../team/ProjectTabs";

export function TabSlot(props: {
  tab: ProjectTab;
  tabs: ProjectTabs;
  children: JSX.Element;
}) {
  return (
    <div
      role="tabpanel"
      id={props.tabs.ids(props.tab).panel}
      aria-labelledby={props.tabs.ids(props.tab).tab}
      class={`project-panel project-panel-${props.tab}`}
      tabindex="0"
      hidden={props.tabs.selected() !== props.tab}
    >
      {props.children}
    </div>
  );
}
