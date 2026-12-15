// The project page's tab bar. The selected tab lives in the address
// (`&tab=tasks`), so a reload keeps it and a link opens it; changing tabs
// replaces the history entry, so Back still leaves the project.
import {
  For,
  createMemo,
  createUniqueId,
  onCleanup,
  onSettled,
  type Accessor,
} from "solid-js";
import { readRegistry, type Registry } from "../registry";
import { strings } from "../strings";
import {
  AgentsIcon,
  BranchIcon,
  CodeIcon,
  GearIcon,
  GridIcon,
  LoopIcon,
  MeetingsIcon,
  TasksIcon,
  TerminalIcon,
} from "./icons";
import "./team.css";

const text = strings.projectTabs;

export const projectTabRegistry = {
  version: 1,
  entries: [
    {
      id: "overview",
      titleKey: "overview",
      order: 0,
      hideable: false,
      icon: GridIcon,
    },
    {
      id: "tasks",
      titleKey: "tasks",
      order: 1,
      hideable: false,
      icon: TasksIcon,
    },
    {
      id: "agents",
      titleKey: "agents",
      order: 2,
      hideable: false,
      icon: AgentsIcon,
    },
    // ADE-73: the project's running agents and shells; only with the core.
    {
      id: "terminals",
      titleKey: "terminals",
      order: 3,
      hideable: true,
      icon: TerminalIcon,
    },
    { id: "code", titleKey: "code", order: 4, hideable: true, icon: CodeIcon },
    {
      id: "worktree",
      titleKey: "worktree",
      order: 5,
      hideable: true,
      icon: BranchIcon,
    },
    { id: "ci", titleKey: "ci", order: 6, hideable: true, icon: LoopIcon },
    {
      id: "meetings",
      titleKey: "meetings",
      order: 7,
      hideable: true,
      icon: MeetingsIcon,
    },
    {
      id: "settings",
      titleKey: "settings",
      order: 8,
      hideable: false,
      icon: GearIcon,
    },
  ],
} as const satisfies Registry<{
  id: string;
  titleKey: keyof typeof text.tabs;
  order: number;
  hideable: boolean;
  icon: typeof GridIcon;
}>;

type ProjectTabEntry = (typeof projectTabRegistry.entries)[number];
export type ProjectTab = ProjectTabEntry["id"];

/** The ids that tie a tab to its panel. */
export type TabIds = (tab: ProjectTab) => { tab: string; panel: string };

export interface ProjectTabs {
  entries: readonly ProjectTabEntry[];
  selected: Accessor<ProjectTab>;
  select(tab: ProjectTab): void;
  ids: TabIds;
}

/**
 * `hidden` takes tabs off the bar while it says so: single-agent mode has no
 * «Задачи» and «Агенты» (adapters.md 9). A link to a hidden tab opens «Обзор».
 */
export function createProjectTabs(
  tabFromRoute: Accessor<string>,
  selectTab: (tab: ProjectTab) => void,
  hidden: Accessor<readonly ProjectTab[]> = () => [],
): ProjectTabs {
  const all = readRegistry("project-tabs", projectTabRegistry);
  const entries = createMemo(() => {
    const off = hidden();
    return all.filter((entry) => !off.includes(entry.id));
  });
  const selected = createMemo(() => {
    const value = tabFromRoute();
    return entries().find((entry) => entry.id === value)?.id ?? "overview";
  });
  const base = createUniqueId();
  return {
    get entries() {
      return entries();
    },
    selected,
    select(tab) {
      if (!entries().some((entry) => entry.id === tab)) return;
      selectTab(tab);
    },
    ids: (tab) => ({
      tab: `${base}-tab-${tab}`,
      panel: `${base}-panel-${tab}`,
    }),
  };
}

/** ARIA tabs: arrow keys, Home and End move and select; Tab leaves the bar. */
export function ProjectTabBar(props: { tabs: ProjectTabs }) {
  const buttons: Partial<Record<ProjectTab, HTMLButtonElement>> = {};
  let row: HTMLDivElement | undefined;

  // ADE-82: a row that scrolls says so with a fade on each side that has
  // more tabs. The side is measured, since the page under the row is not one
  // colour a cover could match (ADE-206's aura).
  // Any overflow counts: a row a pixel too wide still hides part of a tab.
  const showMore = () => {
    if (!row) return;
    const start = Math.abs(row.scrollLeft);
    row.toggleAttribute("data-more-start", start > 0.5);
    row.toggleAttribute(
      "data-more-end",
      row.scrollWidth - row.clientWidth - start > 0.5,
    );
  };
  const observer = new ResizeObserver(showMore);
  onCleanup(() => observer.disconnect());
  // Measured once the row is in the page, then on every resize of the row
  // or a tab.
  onSettled(showMore);

  const onKey = (event: KeyboardEvent, from: ProjectTab) => {
    const projectTabs = props.tabs.entries.map((entry) => entry.id);
    const index = projectTabs.indexOf(from);
    const count = projectTabs.length;
    const next =
      event.key === "ArrowRight"
        ? projectTabs[(index + 1) % count]
        : event.key === "ArrowLeft"
          ? projectTabs[(index - 1 + count) % count]
          : event.key === "Home"
            ? projectTabs[0]
            : event.key === "End"
              ? projectTabs[count - 1]
              : undefined;
    if (!next) return;
    event.preventDefault();
    props.tabs.select(next);
    buttons[next]?.focus();
  };

  return (
    <div
      class="project-tabs"
      role="tablist"
      aria-label={text.label}
      ref={(element) => {
        row = element;
        observer.observe(element);
      }}
      onScroll={showMore}
    >
      <For each={props.tabs.entries}>
        {({ id: tab, icon: Icon, titleKey }) => {
          const selected = () => props.tabs.selected() === tab;
          return (
            <button
              type="button"
              role="tab"
              class="project-tab"
              id={props.tabs.ids(tab).tab}
              aria-controls={props.tabs.ids(tab).panel}
              aria-selected={selected() ? "true" : "false"}
              tabindex={selected() ? 0 : -1}
              ref={(element) => {
                buttons[tab] = element;
                observer.observe(element);
              }}
              onClick={() => props.tabs.select(tab)}
              onKeyDown={(event) => onKey(event, tab)}
            >
              <Icon />
              <span>{text.tabs[titleKey]}</span>
            </button>
          );
        }}
      </For>
    </div>
  );
}

/**
 * «Код», «Worktree», «CI», «Настройки»: one line each until a later card fills
 * them. The line has nothing to focus, so the panel takes focus itself, right
 * after its tab (WAI-ARIA tabs).
 */
export function PlaceholderPanel(props: {
  tab: Exclude<ProjectTab, "overview" | "tasks" | "agents">;
  tabs: ProjectTabs;
}) {
  return (
    <div
      role="tabpanel"
      id={props.tabs.ids(props.tab).panel}
      aria-labelledby={props.tabs.ids(props.tab).tab}
      class="project-panel"
      tabindex="0"
      hidden={props.tabs.selected() !== props.tab}
    >
      <p class="muted">{text.placeholder[props.tab]}</p>
    </div>
  );
}
