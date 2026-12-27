// The team's two tabs on the project page: «Задачи» holds the task board and a
// task's detail, «Агенты» the roster and an agent's live view. Each tab keeps
// its own stack of views. A link to the other tab (a task's reviewer, an
// agent's task) switches tabs; Back from there returns to the tab, the view
// and the very control it was opened from, even after that tab moved on.
import {
  Errored,
  For,
  Loading,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  onSettled,
  untrack,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { visits } from "../actions/hosts";
import { isRendered } from "../format";
import { LimitsCard } from "../overview/LimitsCard";
import { TaskInspection } from "../overview/TaskChanges";
import { strings } from "../strings";
import { AgentView } from "./AgentView";
import type { ProjectTeam } from "./project-team";
import { revealQuietly } from "../actions/arrival";
import { AddRoleView } from "./RoleForm";
import type { ProjectTab, TabIds } from "./ProjectTabs";
import { Roster } from "./Roster";
import type { TeamSession } from "./session";
import { NewBoardTask } from "./BoardTaskForm";
import { newTaskWasOpen } from "./kept-task";
import { TaskBoard, type BoardFilters, type BoardLimits } from "./TaskBoard";
import { TaskPlacesContext, type TaskPlaces } from "./PartyLink";
import { TaskDetail } from "./TaskDetail";
import type { TaskInspectionSlot } from "./task-actions";
import type { MessageAsk } from "./TaskParts";
import "./team.css";
import "./board.css";
import "./sprints.css";

const text = strings.team;
const taskInspection: TaskInspectionSlot = TaskInspection;

export type TeamTab = Extract<ProjectTab, "tasks" | "agents">;
const teamTabs: readonly TeamTab[] = ["tasks", "agents"];

/**
 * A task or an agent another part of the page opens (the overview, the
 * palette); a task may open on one of its messages.
 */
export type TeamTarget =
  | { kind: "task"; id: string; message?: MessageAsk }
  | { kind: "agent"; id: string };

type TeamView =
  | { kind: "board" }
  | { kind: "create" }
  | { kind: "roster" }
  | { kind: "add" }
  | TeamTarget;

/**
 * A view on a tab's stack. `opener` is the `data-opener` of the control in
 * this view that opened the next one: unique within the view, so Back finds
 * that very control even when two in the view open the same agent. `from`
 * is set when this view was opened from the other tab.
 */
interface Frame {
  view: TeamView;
  opener: string | null;
  from: Origin | null;
}

/**
 * The other tab's stack as it stood when it opened a view here, its top
 * holding the opener. Back restores it, so it leads to that view and control
 * even after the owner moved on in that tab.
 */
interface Origin {
  tab: TeamTab;
  frames: Frame[];
}

type Stacks = Record<TeamTab, Frame[]>;

const roots: Record<TeamTab, TeamView> = {
  tasks: { kind: "board" },
  agents: { kind: "roster" },
};

function tabOf(view: TeamView): TeamTab {
  return view.kind === "board" || view.kind === "create" || view.kind === "task"
    ? "tasks"
    : "agents";
}

function viewKey(view: TeamView): string {
  return view.kind === "task" || view.kind === "agent"
    ? `${view.kind}:${view.id}`
    : view.kind;
}

interface TeamNav {
  top(tab: TeamTab): Frame;
  /** Where Back from the view on top of `tab` leads. */
  backTo(tab: TeamTab): TeamView | null;
  /** Open `view` from the control `opener` in the view on top of `from`. */
  open(from: TeamTab, view: TeamView, opener: string): void;
  /** Back from the view on top; `focus` names another control to land on. */
  back(tab: TeamTab, focus?: string): void;
  created(key: string): void;
}

/**
 * What a project without a team shows. The text has nothing to focus, so its
 * panel takes focus itself, right after its tab (WAI-ARIA tabs).
 */
function NoTeam() {
  let region: HTMLDivElement | undefined;
  onSettled(() => {
    const panel = region?.closest<HTMLElement>('[role="tabpanel"]');
    panel?.setAttribute("tabindex", "0");
    return () => panel?.removeAttribute("tabindex");
  });
  return (
    <div class="region-empty" ref={(element) => (region = element)}>
      <p class="empty-title">{strings.page.teamWork.empty}</p>
      <p class="muted">{strings.page.teamWork.text}</p>
    </div>
  );
}

/** The team once loaded; a project without one shows what will be here. */
function TeamLoad(props: {
  team: ProjectTeam;
  children: (session: TeamSession) => JSX.Element;
}) {
  return (
    <Errored
      fallback={(_error, reset) => (
        <div class="region-empty" role="alert">
          <p>{text.loadFailed}</p>
          <button
            type="button"
            onClick={() => {
              props.team.retry();
              reset();
            }}
          >
            {text.retry}
          </button>
        </div>
      )}
    >
      <Loading
        fallback={
          <p class="muted" role="status">
            {text.loading}
          </p>
        }
      >
        <Show when={props.team.session()} keyed fallback={<NoTeam />}>
          {(session) => props.children(session)}
        </Show>
      </Loading>
    </Errored>
  );
}

/** What one tab shows: its root list, or the task or agent on top. */
function TabArea(props: {
  tab: TeamTab;
  single: boolean;
  session: TeamSession;
  nav: TeamNav;
  projectId: string;
  /** The tab is on screen. */
  open: boolean;
  places: TaskPlaces;
}) {
  const view = createMemo(() => props.nav.top(props.tab).view);
  const [filters, setFilters] = createSignal<BoardFilters>({
    view: "board",
    query: "",
    assignee: "",
    label: "",
  });
  const [limits, setLimits] = createSignal<BoardLimits>({});
  const [sprintId, setSprintId] = createSignal("");
  const sprints = props.session.sprints;
  const watchSprints = () =>
    props.tab === "tasks" && props.open && props.session.team.ready;
  createEffect(
    () => (watchSprints() ? sprints?.changes() : undefined),
    (changes) => {
      if (changes !== undefined) void sprints?.refresh(true);
    },
  );
  createEffect(watchSprints, (open) => {
    if (!open || !sprints) return;
    const refresh = () => void sprints.refresh(true);
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  });
  const taskId = createMemo(() => {
    const current = view();
    return current.kind === "task" ? current.id : null;
  });
  const message = () => {
    const current = view();
    return current.kind === "task" ? current.message : undefined;
  };
  // ADE-281: a task of the core opened here goes to the palette's «Недавние»,
  // once per opening.
  let visited: string | null = null;
  createEffect(
    () => {
      const id = taskId();
      return id ? (props.session.task(id) ?? null) : null;
    },
    (task) => {
      if (!task) {
        visited = null;
        return;
      }
      if (!task.recordId || visited === task.id) return;
      visited = task.id;
      const state = task.board?.archived_at
        ? "archived"
        : task.status === "merged" || task.status === "closed"
          ? "closed"
          : "open";
      visits.task?.({
        kind: "task",
        projectId: props.projectId,
        id: task.recordId,
        title: task.title,
        detail: task.id,
        state,
        taskId: null,
        taskKey: task.id,
        roleId: null,
      });
    },
  );
  const agentId = createMemo(() => {
    const current = view();
    return current.kind === "agent" ? current.id : null;
  });
  const backLabel = () => {
    const target = props.nav.backTo(props.tab);
    if (!target) return "";
    switch (target.kind) {
      case "board":
        return text.back.board;
      case "create":
        return text.board.newTask;
      case "roster":
        return text.back.roster;
      case "task":
        return text.back.task(target.id);
      case "agent":
        return text.back.agent(props.session.partyName(target.id));
      case "add":
        return text.roleForm.title;
    }
  };
  const openTask = (task: string, opener: string) =>
    props.nav.open(props.tab, { kind: "task", id: task }, opener);
  const openAgent = (agent: string, opener: string) =>
    props.nav.open(props.tab, { kind: "agent", id: agent }, opener);

  return (
    <Switch>
      <Match when={taskId()} keyed>
        {(id) => (
          <TaskPlacesContext value={props.places}>
            <TaskDetail
              session={props.session}
              taskId={id}
              message={message()}
              active={props.open}
              single={props.single}
              TaskInspection={taskInspection}
              backLabel={backLabel()}
              onBack={() => props.nav.back(props.tab)}
              onOpenAgent={openAgent}
              onOpenTask={openTask}
            />
          </TaskPlacesContext>
        )}
      </Match>
      <Match when={agentId()}>
        {(id) => (
          <AgentView
            session={props.session}
            agentId={id()}
            backLabel={backLabel()}
            onBack={() => props.nav.back(props.tab)}
            onOpenTask={openTask}
          />
        )}
      </Match>
      <Match when={view().kind === "board"}>
        <TaskBoard
          single={props.single}
          session={props.session}
          filters={filters()}
          limits={limits()}
          opener={props.nav.top(props.tab).opener}
          sprintId={sprintId()}
          onSprint={(id) => {
            setSprintId(id);
            setFilters((old) => ({ ...old, label: "", assignee: "" }));
          }}
          onLimit={(column, limit) =>
            setLimits((old) => ({ ...old, [column]: limit }))
          }
          onFilter={(patch) =>
            setFilters((previous) => ({ ...previous, ...patch }))
          }
          onOpenTask={openTask}
          onCreate={(opener) =>
            props.nav.open("tasks", { kind: "create" }, opener)
          }
        />
      </Match>
      <Match when={view().kind === "create"}>
        <NewBoardTask
          session={props.session}
          projectId={props.projectId}
          sprintId={sprintId()}
          backLabel={backLabel()}
          onBack={() => props.nav.back("tasks")}
          onCreated={props.nav.created}
        />
      </Match>
      <Match when={view().kind === "add"}>
        <AddRoleView
          session={props.session}
          backLabel={backLabel()}
          onBack={() => props.nav.back(props.tab)}
          onAdded={(agentId) => props.nav.back(props.tab, `roster:${agentId}`)}
        />
      </Match>
      <Match when={view().kind === "roster"}>
        <Roster
          session={props.session}
          onOpenAgent={openAgent}
          onAddRole={(opener) =>
            props.nav.open(props.tab, { kind: "add" }, opener)
          }
        />
        {/* As in v3-agents: the accounts these agents spend, under them. */}
        <div class="roster-limits">
          <LimitsCard
            title={text.roster.limits}
            projectId={props.projectId}
            open={props.open}
          />
        </div>
      </Match>
    </Switch>
  );
}

/** The «Задачи» and «Агенты» tab panels; the project page owns the tab bar. */
export function TeamPanels(props: {
  projectId: string;
  single: boolean;
  /** The project's page is on screen. */
  active: boolean;
  team: ProjectTeam;
  ids: TabIds;
  selected: ProjectTab;
  /** Show another tab without moving focus to its tab. */
  onTab: (tab: TeamTab) => void;
  /** Receives the way to open a task or an agent from outside the tabs. */
  onLink?: (open: (target: TeamTarget) => void) => void;
  /** ADE-73: the initial launch at the top of «Агенты». */
  agentsLaunch?: JSX.Element;
  /** With a core, the live roles take the place of the team's roster. */
  agentsLive?: JSX.Element;
  /** Wrap the Roles view in the project's Agents sections. */
  agentsLayout?: (roles: () => JSX.Element) => JSX.Element;
  rolesOpen?: boolean;
  /** The way from a task to its roles' terminals and to its folder. */
  places: TaskPlaces;
}) {
  const [stacks, setStacks] = createSignal<Stacks>({
    tasks: untrack(() => newTaskWasOpen(props.projectId))
      ? [
          { view: roots.tasks, opener: "board:new", from: null },
          { view: { kind: "create" }, opener: null, from: null },
        ]
      : [{ view: roots.tasks, opener: null, from: null }],
    agents: [{ view: roots.agents, opener: null, from: null }],
  });
  const panels: Partial<Record<TeamTab, HTMLElement>> = {};

  const top = (tab: TeamTab): Frame =>
    stacks()[tab].at(-1) ?? { view: roots[tab], opener: null, from: null };

  /** Show the tab's view from its top and put focus on its title. */
  // The palette's way here from another tab keeps the page where it was
  // (arrival.ts, review B36).
  const focusTitle = (tab: TeamTab) => {
    const panel = panels[tab];
    const title = panel?.querySelector<HTMLElement>("[data-view-title]");
    if (!panel || !title) return;
    revealQuietly(panel, { block: "start" });
    title.focus({ preventScroll: true });
  };

  const focusOpener = (tab: TeamTab, opener: string | null) => {
    const control = opener
      ? panels[tab]?.querySelector<HTMLElement>(
          `[data-opener="${CSS.escape(opener)}"]`,
        )
      : null;
    if (!control || !isRendered(control)) return false;
    control.focus();
    return true;
  };

  const nav: TeamNav = {
    top,
    backTo(tab) {
      const frames = stacks()[tab];
      const left = frames.at(-1);
      if (left?.from) return left.from.frames.at(-1)?.view ?? null;
      return frames.at(-2)?.view ?? null;
    },
    open(from, view, opener) {
      const target = tabOf(view);
      if (target === from && viewKey(top(from).view) === viewKey(view)) return;
      setStacks((all) => {
        const next: Stacks = { ...all };
        const here = all[from];
        const last = here.at(-1);
        if (last) next[from] = [...here.slice(0, -1), { ...last, opener }];
        next[target] = [
          ...next[target],
          {
            view,
            opener: null,
            from: target === from ? null : { tab: from, frames: next[from] },
          },
        ];
        return next;
      });
      if (target !== from) props.onTab(target);
      onSettled(() => focusTitle(target));
    },
    back(tab, focus) {
      const frames = stacks()[tab];
      const left = frames.at(-1);
      if (!left || frames.length < 2) return;
      const leavingView = panels[tab]?.querySelector(".team-view");
      const origin = left.from;
      const returnTo = origin?.tab ?? tab;
      const returned = (origin?.frames ?? frames.slice(0, -1)).at(-1);
      const opener = focus ?? returned?.opener;
      setStacks((all) => {
        const next: Stacks = { ...all, [tab]: frames.slice(0, -1) };
        if (origin) next[origin.tab] = origin.frames;
        return next;
      });
      if (returnTo !== tab) props.onTab(returnTo);
      const canRestore = () => {
        const focused = document.activeElement;
        return (
          props.selected === returnTo &&
          top(returnTo) === returned &&
          (!focused ||
            focused === document.body ||
            leavingView?.contains(focused))
        );
      };
      onSettled(() => {
        if (!canRestore() || focusOpener(returnTo, opener ?? null)) return;
        requestAnimationFrame(() => {
          if (canRestore() && !focusOpener(returnTo, opener ?? null))
            focusTitle(returnTo);
        });
      });
    },
    created(id) {
      setStacks((all) => {
        if (all.tasks.at(-1)?.view.kind !== "create") return all;
        return {
          ...all,
          tasks: [
            ...all.tasks.slice(0, -2),
            { view: roots.tasks, opener: `board:${id}`, from: null },
            { view: { kind: "task", id }, opener: null, from: null },
          ],
        };
      });
      onSettled(() => focusTitle("tasks"));
    },
  };

  /**
   * Open a task or an agent from the overview («Ждёт вас», «Диалог»): the tab
   * shows that view whatever it showed before, and Back leads to the board or
   * the roster with focus on the view's own row, as if opened from there.
   */
  props.onLink?.((target) => {
    const tab = tabOf(target);
    const opener = `${tab === "tasks" ? "board" : "roster"}:${target.id}`;
    setStacks((all) => ({
      ...all,
      [tab]: [
        { view: roots[tab], opener, from: null },
        { view: target, opener: null, from: null },
      ],
    }));
    props.onTab(tab);
    onSettled(() => focusTitle(tab));
  });

  return (
    <>
      <For each={props.single ? (["tasks"] as const) : teamTabs}>
        {(tab) => {
          const board = () => (
            <TeamLoad team={props.team}>
              {(session) => (
                <TabArea
                  tab={tab}
                  single={props.single ?? false}
                  session={session}
                  nav={nav}
                  projectId={props.projectId}
                  places={props.places}
                  open={
                    props.active &&
                    props.selected === tab &&
                    (tab !== "agents" || props.rolesOpen !== false)
                  }
                />
              )}
            </TeamLoad>
          );
          // Every read of `agentsLive` builds the roster anew, so it is read once: a second one
          // would stay off the page and still ask the core for all that the first one asks.
          const content = () => (
            <>
              {tab === "agents" ? props.agentsLaunch : null}
              {(tab === "agents" ? props.agentsLive : undefined) ?? board()}
            </>
          );
          return (
            <div
              role="tabpanel"
              id={props.ids(tab).panel}
              aria-labelledby={props.ids(tab).tab}
              class="project-panel team-work"
              hidden={props.selected !== tab}
              ref={(element) => (panels[tab] = element)}
            >
              {tab === "agents" && props.agentsLayout
                ? props.agentsLayout(content)
                : content()}
            </div>
          );
        }}
      </For>
    </>
  );
}
