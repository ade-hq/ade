// «Worktree»: a row with the number of linked worktrees; opened, the main
// checkout and a preview of the linked worktrees with the most changes.
// «Все N» opens the tab.
import {
  For,
  Loading,
  Show,
  createMemo,
  createSignal,
  useContext,
} from "solid-js";
import {
  ProjectsSourceContext,
  linkedWorktreeCount,
  type Project,
  type Worktree,
} from "../data/projects-source";
import { BranchIcon, ChevronRight, FolderIcon } from "../shell/icons";
import { strings } from "../strings";
import { changeCount, type WorktreeStatus } from "./overview-source";
import { ListPreview, PlaceLink, RowBlock } from "./parts";

const text = strings.overview.worktree;

/** Rows the card shows, the main checkout included. */
const worktreesShown = 3;

function changes(
  statuses: Readonly<Record<string, WorktreeStatus>>,
  worktree: Worktree,
): number | null {
  const status = statuses[worktree.id];
  return status ? changeCount(status) : null;
}

/** The main checkout first, then linked worktrees by most changes. */
function rankedWorktrees(
  worktrees: readonly Worktree[],
  statuses: Readonly<Record<string, WorktreeStatus>>,
): Worktree[] {
  const main = worktrees.filter((worktree) => worktree.location === "main");
  const linked = worktrees
    .filter((worktree) => worktree.location !== "main")
    .map((worktree, index) => ({
      worktree,
      index,
      changes: changes(statuses, worktree) ?? -1,
    }))
    .sort((a, b) => b.changes - a.changes || a.index - b.index)
    .map((entry) => entry.worktree);
  return [...main, ...linked];
}

function WorktreeRow(props: {
  worktree: Worktree;
  statuses: Readonly<Record<string, WorktreeStatus>>;
}) {
  const count = () => changes(props.statuses, props.worktree);
  return (
    <li class="ov-wt" data-state={props.worktree.state}>
      <BranchIcon />
      <span
        class="ov-wt-branch"
        translate="no"
        title={props.worktree.branch ?? undefined}
      >
        {props.worktree.branch ?? text.noBranch}
      </span>
      <Show when={props.worktree.location === "main"}>
        <span class="ov-tag">{text.main}</span>
      </Show>
      <span class="ov-wt-changes">
        <Show
          when={count() !== null}
          fallback={
            strings.page.worktrees.state[props.worktree.state] ||
            strings.overview.noData
          }
        >
          {text.changes(count() ?? 0)}
        </Show>
      </span>
    </li>
  );
}

function WorktreeRows(props: {
  projectId: string;
  statuses: Readonly<Record<string, WorktreeStatus>>;
}) {
  const source = useContext(ProjectsSourceContext);
  const worktrees = createMemo(() => source.listWorktrees(props.projectId));
  const ranked = createMemo(() => rankedWorktrees(worktrees(), props.statuses));
  return (
    <ListPreview count={ranked().length} initial={worktreesShown}>
      {(limit, id) => (
        <ul class="ov-wts" id={id}>
          <For each={ranked().slice(0, limit())}>
            {(worktree) => (
              <WorktreeRow worktree={worktree} statuses={props.statuses} />
            )}
          </For>
        </ul>
      )}
    </ListPreview>
  );
}

export function WorktreeCard(props: {
  project: Project;
  statuses: Readonly<Record<string, WorktreeStatus>>;
  worktreeHref: string;
  onOpen: () => void;
}) {
  const linked = () => linkedWorktreeCount(props.project);
  const [expanded, setExpanded] = createSignal(false);
  return (
    <RowBlock
      area="worktree"
      icon={<FolderIcon />}
      title={text.title}
      summary={strings.projects.worktreeCount(linked())}
      expanded={expanded()}
      onToggle={() => setExpanded((open) => !open)}
      end={
        <PlaceLink
          class="ov-link"
          href={props.worktreeHref}
          onOpen={props.onOpen}
        >
          {text.all(props.project.summary.worktrees.total)}
          <span class="visually-hidden"> {text.title}</span>
          <ChevronRight />
        </PlaceLink>
      }
    >
      <Loading
        fallback={
          <p class="muted" role="status">
            {strings.page.worktrees.loading}
          </p>
        }
      >
        <WorktreeRows projectId={props.project.id} statuses={props.statuses} />
      </Loading>
    </RowBlock>
  );
}
