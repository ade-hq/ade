// The project page's tab bar. The selected tab lives in the address
// (`&tab=tasks`), so a reload keeps it and a link opens it; changing tabs
// replaces the history entry, so Back still leaves the project.
import {
  For,
  createEffect,
  createMemo,
  createUniqueId,
  onCleanup,
  onSettled,
  type Accessor,
} from "solid-js";
import { ChevronLeft } from "../components/icons";
import { readRegistry, type Registry } from "../registry";
import { strings } from "../strings";
import {
  AgentsIcon,
  BranchIcon,
  ChevronRight,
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
      id: "team",
      titleKey: "team",
      order: 8,
      hideable: true,
      icon: AgentsIcon,
    },
    {
      id: "settings",
      titleKey: "settings",
      order: 9,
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
 * `hidden` takes tabs off the bar while it says so. A link to a hidden tab
 * opens «Обзор».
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
  let frame: HTMLDivElement | undefined;
  let row: HTMLDivElement | undefined;

  const showMore = () => {
    if (!row) return;
    const start = row.scrollLeft;
    const moreStart = start > 0.5;
    const moreEnd = row.scrollWidth - row.clientWidth - start > 0.5;
    const viewport = row.getBoundingClientRect();
    const { scrollPaddingLeft, scrollPaddingRight } = getComputedStyle(row);
    const left =
      viewport.left + (moreStart ? parseFloat(scrollPaddingLeft) : 0);
    const right =
      viewport.right - (moreEnd ? parseFloat(scrollPaddingRight) : 0);
    const labels = Array.from(
      row.querySelectorAll(".project-tab > span"),
      (label) => {
        const bounds = label.getBoundingClientRect();
        return {
          label,
          clipped: bounds.left < left - 0.5 || bounds.right > right + 0.5,
        };
      },
    );
    row.toggleAttribute("data-more-start", moreStart);
    row.toggleAttribute("data-more-end", moreEnd);
    for (const { label, clipped } of labels)
      label.toggleAttribute("data-clipped", clipped);
  };

  const revealSelected = (tab: ProjectTab) => {
    const button = buttons[tab];
    if (!row || !button) return;
    const viewport = row.getBoundingClientRect();
    const target = button.getBoundingClientRect();
    const { scrollPaddingLeft, scrollPaddingRight } = getComputedStyle(row);
    const left = target.left - viewport.left - parseFloat(scrollPaddingLeft);
    const right =
      target.right - viewport.right + parseFloat(scrollPaddingRight);
    // Scroll just the tabs. Opening a deep link must leave the pane in place.
    if (left < 0) row.scrollLeft += left;
    else if (right > 0) row.scrollLeft += right;
    showMore();
  };

  const updateLayout = () => {
    if (!frame || !row) return;
    // Compare with the whole frame so the space reserved for the end button
    // does not keep the controls visible after the tabs fit again.
    frame.toggleAttribute("data-overflow", row.scrollWidth > frame.clientWidth);
    revealSelected(props.tabs.selected());
  };
  const observer = new ResizeObserver(updateLayout);
  onCleanup(() => observer.disconnect());
  onSettled(updateLayout);
  createEffect(
    () => [props.tabs.entries, props.tabs.selected()] as const,
    updateLayout,
  );

  const scrollTabs = (direction: -1 | 1) => {
    if (!row) return;
    const { scrollPaddingLeft, scrollPaddingRight } = getComputedStyle(row);
    const fade = parseFloat(
      direction === 1 ? scrollPaddingLeft : scrollPaddingRight,
    );
    row.scrollLeft += direction * Math.max(1, row.clientWidth - fade);
    showMore();
  };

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
    buttons[next]?.focus({ preventScroll: true });
  };

  return (
    <div
      class="project-tabs-frame"
      ref={(element) => {
        frame = element;
        observer.observe(element);
      }}
    >
      <button
        class="icon-button project-tabs-scroll project-tabs-scroll-start"
        type="button"
        aria-label={text.scrollStart}
        title={text.scrollStart}
        tabindex="-1"
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => scrollTabs(-1)}
      >
        <ChevronLeft />
      </button>
      <div
        class="project-tabs"
        role="tablist"
        aria-label={text.label}
        ref={(element) => (row = element)}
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
                aria-label={text.tabs[titleKey]}
                aria-selected={selected() ? "true" : "false"}
                tabindex={selected() ? 0 : -1}
                ref={(element) => {
                  buttons[tab] = element;
                  observer.observe(element);
                  onCleanup(() => {
                    observer.unobserve(element);
                    delete buttons[tab];
                  });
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
      <button
        class="icon-button project-tabs-scroll project-tabs-scroll-end"
        type="button"
        aria-label={text.scrollEnd}
        title={text.scrollEnd}
        tabindex="-1"
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => scrollTabs(1)}
      >
        <ChevronRight />
      </button>
    </div>
  );
}

/**
 * «Код», «Worktree», «CI», «Настройки»: one line each until a later card fills
 * them. The line has nothing to focus, so the panel takes focus itself, right
 * after its tab (WAI-ARIA tabs).
 */
export function PlaceholderPanel(props: {
  tab: Exclude<ProjectTab, "overview" | "tasks" | "agents" | "team">;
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
