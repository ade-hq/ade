import { For, Show, createMemo, createSignal, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { useControlActions } from "../core/ApprovalRows";
import { comesBack, comesBackShort } from "../core/comes-back";
import { FirstRun } from "../core/FirstRun";
import { handedIn, handedInCard } from "../core/handed-in";
import { NewProjectButton } from "../core/NewProject";
import { useAway, useCore, useCut } from "../core/parts";
import {
  leadingAgent,
  longestWaiting,
  linkedWorktreeCount,
  namedTerminal,
  singleAgentMode,
  type Project,
} from "../data/projects-source";
import { ClientMark } from "../clients/ClientMark";
import { folderHead, type FolderHead } from "../data/folder-head";
import { initial } from "../format";
import { BranchIcon, PlusIcon, TerminalIcon } from "../shell/icons";
import { opensInPlace } from "../shell/Sections";
import type { Common_ProjectCreation } from "../ipc/wire.generated";
import { strings } from "../strings";
import { creationLine, unfinishedLine } from "../wizard/creation";

const text = strings.projects;
const filterText = strings.shell.filter;
const cardText = strings.shell.card;

/**
 * ADE-266 (a): how many of the project's terminals run, as its terminal tabs
 * show them. A core page counts the live terminals it holds, so the header,
 * the row and the agent's own tab agree; the demo keeps its summary. Without a
 * connection the terminals it holds may be old, and the number is null.
 */
export function useRunning(
  unknown: () => boolean = useAway(),
): (project: Project) => number | null {
  const core = useCore();
  return (project) => {
    if (!core) return project.summary.terminals.running;
    if (unknown()) return null;
    return core
      .terminals(project.id)
      .filter((terminal) => terminal.state === "running").length;
  };
}

/** The words for a folder that is on no branch (ADE-851). */
export function noBranchWords(
  head: Exclude<FolderHead, { kind: "branch" }>,
): string {
  const words = strings.shell.folder;
  return head.kind === "detached"
    ? words.detached(head.commit)
    : words[head.kind];
}

/** What a project's main folder is on (ADE-851). */
export function useFolderHead(): (project: Project) => FolderHead {
  const core = useCore();
  return (project) =>
    folderHead(
      project.state,
      core
        ? core.worktrees(project.id)?.find((tree) => tree.location === "main")
        : project.folder,
    );
}

/**
 * The plan starts nobody in this project (ADE-549). A folder with a problem and
 * a lost connection have their own words, which come first.
 */
export function usePaused(): (project: Project) => boolean {
  const away = useAway();
  return (project) =>
    Boolean(project.paused) && project.state === "ok" && !away();
}

/** A project with a live terminal: the «Активные» filter and the green dot. */
export function isActiveProject(
  project: Project,
  running: number | null,
): boolean {
  return project.state === "ok" && running !== null && running > 0;
}

/**
 * The row's dot: green when active, amber or red for a problem, amber too
 * while an agent waits for the owner or the project is paused, grey otherwise.
 */
function projectTone(
  project: Project,
  running: number | null,
  amber: boolean,
): "active" | "idle" | "warn" | "danger" {
  if (project.state === "not_a_repository") return "danger";
  if (project.state !== "ok" || amber) return "warn";
  return isActiveProject(project, running) ? "active" : "idle";
}

export function ProjectIcon(props: { name: string; large?: boolean }) {
  return (
    <span class={["project-icon", { large: props.large }]} aria-hidden="true">
      {initial(props.name)}
    </span>
  );
}

/** The line under a project's name: a problem if there is one, else its worktrees and live terminals. */
/** The state line's words: the worktrees and live terminals, or the problem. */
export function projectStateText(
  project: Project,
  running: number | null,
): string {
  if (project.state !== "ok") return text.state[project.state];
  const worktrees = text.worktreeCount(linkedWorktreeCount(project));
  return running
    ? `${worktrees} · ${text.runningTerminals(running)}`
    : worktrees;
}

export function ProjectStateLine(props: { project: Project }) {
  const running = useRunning();
  return (
    <span
      class="state-line"
      data-state={props.project.state}
      data-active={
        isActiveProject(props.project, running(props.project)) ? "" : undefined
      }
    >
      <span class="state-dot" aria-hidden="true" />
      <span>{projectStateText(props.project, running(props.project))}</span>
    </span>
  );
}

/**
 * The card's second line (ADE-73): the folder's branch and what the project's
 * agent is doing, «main · Claude Code работает». The path is in the tooltip.
 * A core project reads its live terminals; the demo carries its agent. Without
 * a connection the line says so in the agent's place.
 */
function ProjectLine(props: { project: Project }) {
  const core = useCore();
  const away = useAway();
  const agent = () => {
    if (!core) return props.project.agent;
    return away() ? null : leadingAgent(core.terminals(props.project.id));
  };
  const actions = useControlActions();
  const folderOf = useFolderHead();
  /** The words of the card, and in full for its tooltip. */
  const folder = () => {
    // «Папка не найдена» in the card's foot says it already.
    if (props.project.state === "missing") return { words: "", full: "" };
    const head = folderOf(props.project);
    const full = head.kind === "branch" ? head.name : noBranchWords(head);
    // Shorter on the card than in the header: it has one line for them.
    const words =
      head.kind === "detached" && head.commit
        ? strings.shell.folder.commit(head.commit)
        : full;
    return { words, full };
  };
  // A problem of the folder is said in the card's foot, so its words may give
  // way as a branch does. Without one, nothing else on the card says them.
  const noBranch = () =>
    props.project.state === "ok" && folderOf(props.project).kind !== "branch";
  /** ADE-763: an agent that adehq starts again is not just stopped. */
  const again = () => {
    const named = core && namedTerminal(core.terminals(props.project.id));
    const back =
      named?.agent &&
      comesBack(named, actions()?.recovery(named.agent.role_id));
    return back && comesBackShort(back);
  };
  /** ADE-1208: nor is an agent that handed its work in. */
  const handed = () => {
    const named = core && namedTerminal(core.terminals(props.project.id));
    const hand =
      named?.agent && handedIn(named, actions()?.recovery(named.agent.role_id));
    return hand && handedInCard(hand);
  };
  // The client shows as its mark, its name is read; the state is the words.
  return (
    <span
      class="project-item-line"
      data-no-branch={noBranch() ? "" : undefined}
    >
      <span
        class="project-item-branch"
        translate="no"
        title={folder().full}
        hidden={!folder().words}
      >
        {folder().words}
      </span>
      <span class="project-item-agent">
        {/* Clipped from view where the state starts a line, but read:
              with no branch to join, it is not there. */}
        <Show when={folder().words}>
          <span class="project-item-joint">{" · "}</span>
        </Show>
        <Show
          when={agent()}
          fallback={
            <span class="project-item-state">
              {away() ? strings.shell.badge.away : cardText.noAgent}
            </span>
          }
        >
          {(current) => {
            const label = () => {
              const { state, firstMessage, background, waits } = current();
              if (waits) return cardText.waits[waits];
              const back = again();
              if (back) return back;
              if (firstMessage) return cardText.firstMessage;
              if (background) return cardText.background[background];
              if (state !== "standalone")
                return handed() ?? cardText.agentState[state];
              return singleAgentMode(props.project, Boolean(core))
                ? strings.team.global.handStarted.toLocaleLowerCase(
                    strings.locale,
                  )
                : strings.team.global.outsideRole;
            };
            return (
              <>
                <ClientMark client={current().client} />
                <span class="project-item-state">
                  <span
                    class={{
                      "visually-hidden": current().state !== "standalone",
                    }}
                  >
                    {`${strings.accounts.clients[current().client]} `}
                  </span>
                  {label()}
                </span>
              </>
            );
          }}
        </Show>
      </span>
    </span>
  );
}

/**
 * The row's last line in one fixed format: worktrees and live terminals as
 * figures under their icons, or the problem when the folder is not usable.
 * The figures are hidden from screen readers, which read the words instead.
 */
function ProjectCounts(props: { project: Project; id: string }) {
  const worktrees = () => linkedWorktreeCount(props.project);
  const count = useRunning();
  const running = () => count(props.project);
  const paused = usePaused();
  return (
    <Show
      when={props.project.state === "ok"}
      fallback={
        <span
          id={props.id}
          class="project-item-counts"
          data-state={props.project.state}
        >
          <span class="project-item-problem">
            {text.state[props.project.state]}
          </span>
        </span>
      }
    >
      <span id={props.id} class="project-item-counts">
        <span class="visually-hidden">
          {running() === null
            ? text.worktreeCount(worktrees())
            : cardText.counts(
                text.worktreeCount(worktrees()),
                running()
                  ? text.runningTerminals(running()!)
                  : cardText.noTerminals,
              )}
        </span>
        <span class="project-item-figures" aria-hidden="true">
          <span class="project-item-figure">
            <BranchIcon />
            {strings.number(worktrees())}
          </span>
          <Show when={running() !== null}>
            <span class="project-item-sep">·</span>
            <span
              class="project-item-figure"
              data-live={running() ? "" : undefined}
            >
              <TerminalIcon />
              {strings.number(running() ?? 0)}
            </span>
          </Show>
        </span>
        <Show when={paused(props.project)}>
          <span class="project-item-paused">{strings.shell.badge.paused}</span>
        </Show>
      </span>
    </Show>
  );
}

function ProjectItem(props: {
  project: Project;
  selected: boolean;
  href: string;
  onOpen: (projectId: string) => void;
}) {
  const core = useCore();
  const away = useAway();
  const running = useRunning();
  const paused = usePaused();
  const nameId = createUniqueId();
  const detailsId = createUniqueId();
  const rootLabelId = createUniqueId();
  const outsideRoot = () => {
    const root = core?.projectsRoot();
    const path = props.project.canonical_path;
    if (!root || !path) return false;
    // A Windows canonical path starts with a drive. On Unix a backslash can
    // be part of a filename, so only normalize separators on Windows.
    const normalize = (value: string) =>
      root.startsWith("/") ? value : value.replaceAll("\\", "/");
    const prefix = normalize(root).replace(/\/+$/, "");
    const canonical = normalize(path);
    return canonical !== prefix && !canonical.startsWith(`${prefix}/`);
  };
  return (
    <a
      class="project-item"
      href={props.href}
      data-project-id={props.project.id}
      data-outside-root={outsideRoot() ? "" : undefined}
      aria-current={props.selected ? "page" : undefined}
      aria-labelledby={nameId}
      aria-describedby={
        outsideRoot() ? `${detailsId} ${rootLabelId}` : detailsId
      }
      title={cardText.tooltip(props.project.name, props.project.path)}
      onClick={(event) => {
        if (!opensInPlace(event)) return;
        event.preventDefault();
        props.onOpen(props.project.id);
      }}
    >
      <ProjectIcon name={props.project.name} />
      <span class="project-item-text">
        <span id={nameId} class="project-item-name">
          {props.project.name}
        </span>
        <ProjectLine project={props.project} />
        <ProjectCounts project={props.project} id={detailsId} />
        <Show when={props.project.creation}>
          {(ref) => (
            <span class="project-item-creation">
              {unfinishedLine(
                ref(),
                props.project.agent_mode ?? "single",
                core
                  ?.creation()
                  ?.list()
                  .find((item) => item.id === ref().id),
              )}
            </span>
          )}
        </Show>
        <Show when={outsideRoot()}>
          <span id={rootLabelId} class="project-item-root-label">
            {text.outsideRoot}
          </span>
        </Show>
      </span>
      <span
        class="project-dot"
        data-tone={projectTone(
          props.project,
          running(props.project),
          paused(props.project) ||
            Boolean(
              core &&
              !away() &&
              longestWaiting(core.terminals(props.project.id)),
            ),
        )}
        aria-hidden="true"
      />
    </a>
  );
}

type ProjectFilter = "all" | "active" | "archive";
const filters: readonly ProjectFilter[] = ["all", "active", "archive"];

function FilterEmpty(props: { title: string; text?: string }) {
  return (
    <div class="filter-empty" role="status">
      <p class="empty-title">{props.title}</p>
      <Show when={props.text}>{(line) => <p class="muted">{line()}</p>}</Show>
    </div>
  );
}

export function ProjectsRail(props: {
  projects: readonly Project[];
  selectedId: string | null;
  href: (projectId: string) => string;
  onOpen: (projectId: string) => void;
  /** Opens «Новый проект»; without it the button waits for its card. */
  onNewProject?: () => void;
  /** Opens a creation in «Новый проект». */
  onOpenCreation?: (creation: Common_ProjectCreation) => void;
  sandboxAction?: JSX.Element;
}) {
  const core = useCore();
  // ADE-651: a phone's page connects anew many times a day. The rows and the
  // choice stay as they were read last, so the list does not move under the
  // finger; only a cut takes them away.
  const cut = useCut();
  const running = useRunning(cut);
  const creationsId = createUniqueId();
  // Creations not done (projects.md 2.6), until the owner dismisses them.
  const creations = () =>
    (core?.creation()?.list() ?? []).filter((item) => item.state !== "done");
  const [chosen, setFilter] = createSignal<ProjectFilter>("all");
  /** Which projects are active is unknown after a cut: all are shown. */
  const filter = () => (chosen() === "active" && cut() ? "all" : chosen());
  const counts = createMemo((): Record<ProjectFilter, number> => ({
    all: props.projects.length,
    active: props.projects.filter((project) =>
      isActiveProject(project, running(project)),
    ).length,
    // No project leaves the list yet (`project.remove` comes later).
    archive: 0,
  }));
  const shown = createMemo(() => {
    const current = filter();
    if (current === "archive") return [];
    return current === "active"
      ? props.projects.filter((project) =>
          isActiveProject(project, running(project)),
        )
      : props.projects;
  });

  return (
    <nav id="projects" class="rail" aria-labelledby="projects-heading">
      <div class="rail-heading">
        <h2 id="projects-heading" tabindex="-1">
          {text.heading}
        </h2>
        {/* The real source adds a project by path; the demo opens the wizard. */}
        <NewProjectButton
          fallback={
            <button
              type="button"
              class="primary"
              data-new-project=""
              disabled={!props.onNewProject}
              onClick={() => props.onNewProject?.()}
            >
              <PlusIcon />
              {text.newProject}
            </button>
          }
        />
      </div>
      {props.sandboxAction}
      <FirstRun projects={props.projects} />
      <Show when={creations().length > 0}>
        <section class="creation-rows" aria-labelledby={creationsId}>
          <h3 id={creationsId} class="creation-rows-title">
            {strings.wizard.core.rows}
          </h3>
          <ul class="project-list">
            <For each={creations()} keyed={(item) => item.id}>
              {(creation) => (
                <li>
                  <button
                    type="button"
                    class="project-item creation-item"
                    data-creation-id={creation().id}
                    data-state={creation().state}
                    onClick={() => props.onOpenCreation?.(creation())}
                  >
                    <ProjectIcon name={creation().name} />
                    <span class="project-item-text">
                      <span class="project-item-name">{creation().name}</span>
                      <span class="project-item-line" translate="no">
                        {creation().path}
                      </span>
                      <span class="project-item-creation">
                        {creationLine(creation())}
                      </span>
                    </span>
                    <span
                      class="project-dot"
                      data-tone={
                        creation().state === "failed"
                          ? "danger"
                          : creation().state === "cancelled"
                            ? "idle"
                            : "warn"
                      }
                      aria-hidden="true"
                    />
                  </button>
                </li>
              )}
            </For>
          </ul>
        </section>
      </Show>
      <Show
        when={props.projects.length > 0}
        fallback={
          <section class="empty-list" aria-label={text.listLabel}>
            <h3>{text.emptyTitle}</h3>
            <p>{text.emptyText}</p>
          </section>
        }
      >
        <div class="filter-tabs" role="group" aria-label={filterText.label}>
          <For each={filters}>
            {(name) => (
              <button
                type="button"
                aria-pressed={filter() === name ? "true" : "false"}
                disabled={name === "active" && cut()}
                onClick={() => setFilter(name)}
              >
                {filterText[name]}{" "}
                {/* As in the references, only «Активные» shows its figure;
                    every filter still says it to a screen reader. */}
                <Show when={name !== "active" || !cut()}>
                  <span class={name === "active" ? "count" : "visually-hidden"}>
                    {strings.number(counts()[name])}
                  </span>
                </Show>
              </button>
            )}
          </For>
        </div>
        <Show
          when={shown().length > 0}
          fallback={
            filter() === "archive" ? (
              <FilterEmpty
                title={filterText.archiveEmpty}
                text={filterText.archiveText}
              />
            ) : (
              <FilterEmpty
                title={filterText.noneActive}
                text={filterText.noneActiveText}
              />
            )
          }
        >
          <ul class="project-list" aria-label={text.listLabel}>
            <For each={shown()} keyed={(project) => project.id}>
              {(project) => (
                <li>
                  <ProjectItem
                    project={project()}
                    selected={props.selectedId === project().id}
                    href={props.href(project().id)}
                    onOpen={props.onOpen}
                  />
                </li>
              )}
            </For>
          </ul>
        </Show>
      </Show>
    </nav>
  );
}
