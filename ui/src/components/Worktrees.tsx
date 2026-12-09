import {
  For,
  Loading,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  useContext,
} from "solid-js";
import {
  ProjectsSourceContext,
  linkedWorktreeCount,
  type Project,
  type Worktree,
} from "../data/projects-source";
import { folderName } from "../format";
import { strings } from "../strings";
import { BranchIcon, ChevronDown, FolderIcon } from "./icons";

const text = strings.page.worktrees;

function WorktreeItem(props: { worktree: Worktree }) {
  return (
    <li class="worktree" data-state={props.worktree.state}>
      <span class="worktree-folder" translate="no">
        <FolderIcon />
        <span>{folderName(props.worktree)}</span>
      </span>
      <span class="worktree-branch">
        <BranchIcon />
        <Show
          when={props.worktree.branch}
          fallback={<span class="muted">{text.noBranch}</span>}
        >
          {(branch) => <span translate="no">{branch()}</span>}
        </Show>
      </span>
      <Show when={props.worktree.location === "external"}>
        <span class="worktree-path" translate="no">
          {props.worktree.path}
        </span>
      </Show>
      <Show
        when={
          props.worktree.location === "external" ||
          props.worktree.state !== "ready"
        }
      >
        <span class="badges">
          <Show when={props.worktree.location === "external"}>
            <span class="badge">{text.external}</span>
          </Show>
          <Show when={props.worktree.state !== "ready"}>
            <span class="badge" data-state={props.worktree.state}>
              {text.state[props.worktree.state]}
            </span>
          </Show>
        </span>
      </Show>
    </li>
  );
}

function WorktreeList(props: { projectId: string }) {
  const source = useContext(ProjectsSourceContext);
  const worktrees = createMemo(() => source.listWorktrees(props.projectId));
  const linked = createMemo(() =>
    worktrees().filter((worktree) => worktree.location !== "main"),
  );
  return (
    <ul class="worktree-list">
      <For each={linked()}>
        {(worktree) => <WorktreeItem worktree={worktree} />}
      </For>
    </ul>
  );
}

/** Worktrees beside the project: collapsed to a count until the owner opens them. */
export function Worktrees(props: { project: Project }) {
  const [expanded, setExpanded] = createSignal(false);
  const panelId = createUniqueId();
  const titleId = createUniqueId();
  const count = () => linkedWorktreeCount(props.project);
  return (
    <Show
      when={count() > 0}
      fallback={
        <section class="row" aria-labelledby={titleId}>
          <FolderIcon />
          <h3 id={titleId} class="row-title">
            {text.title}
          </h3>
          <p class="row-summary">{text.none}</p>
        </section>
      }
    >
      <section class="row-group">
        <h3 class="row-heading">
          <button
            type="button"
            class="row-toggle"
            aria-expanded={expanded() ? "true" : "false"}
            aria-controls={panelId}
            onClick={() => setExpanded((open) => !open)}
          >
            <FolderIcon />
            <span class="row-title">{text.title}</span>{" "}
            <span class="count">{strings.number(count())}</span>
            <span class="chevron">
              <ChevronDown />
            </span>
          </button>
        </h3>
        <div id={panelId} class="row-panel" hidden={!expanded()}>
          <Show when={expanded()}>
            <Loading
              fallback={
                <p class="muted" role="status">
                  {text.loading}
                </p>
              }
            >
              <WorktreeList projectId={props.project.id} />
            </Loading>
          </Show>
        </div>
      </section>
    </Show>
  );
}
