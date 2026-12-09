// «Worktree»: every worktree Git lists for the project, the main checkout
// first, with branch, state and change counts from `worktree.list`.
import { For, Loading, Show, createMemo, useContext } from "solid-js";
import {
  ProjectsSourceContext,
  type Project,
  type Worktree,
} from "../data/projects-source";
import { folderName } from "../format";
import { BranchIcon, FolderIcon } from "../shell/icons";
import { strings } from "../strings";
import {
  OverviewSourceContext,
  changeCount,
  type WorktreeStatus,
} from "./overview-source";
import { TabPanel } from "./TabPanel";

const text = strings.overview.worktreeTab;
const states = strings.page.worktrees.state;

function StatusLine(props: { status: WorktreeStatus }) {
  const parts = () =>
    [
      strings.overview.worktree.changes(changeCount(props.status)),
      props.status.ahead > 0 ? text.ahead(props.status.ahead) : null,
      props.status.behind > 0 ? text.behind(props.status.behind) : null,
    ].filter((part): part is string => part !== null);
  return <span class="wt-status">{parts().join(" · ")}</span>;
}

function WorktreeEntry(props: {
  worktree: Worktree;
  status: WorktreeStatus | undefined;
}) {
  return (
    <li class="wt-entry" data-state={props.worktree.state}>
      <span class="wt-folder" translate="no">
        <FolderIcon />
        <span>{folderName(props.worktree)}</span>
      </span>
      <span class="wt-branch">
        <BranchIcon />
        <Show
          when={props.worktree.branch}
          fallback={
            <span class="muted">{strings.page.worktrees.noBranch}</span>
          }
        >
          {(branch) => <span translate="no">{branch()}</span>}
        </Show>
      </span>
      <span class="wt-tags">
        <Show when={props.worktree.location === "main"}>
          <span class="ov-tag">{strings.overview.worktree.main}</span>
        </Show>
        <Show when={props.worktree.location === "external"}>
          <span class="badge">{text.external}</span>
        </Show>
        <Show when={props.worktree.state !== "ready"}>
          <span class="badge" data-state={props.worktree.state}>
            {states[props.worktree.state]}
          </span>
        </Show>
        <Show when={props.status}>
          {(status) => <StatusLine status={status()} />}
        </Show>
      </span>
      <Show when={props.worktree.location === "external"}>
        <span class="wt-path" translate="no">
          {props.worktree.path}
        </span>
      </Show>
    </li>
  );
}

function WorktreeEntries(props: { projectId: string }) {
  const projects = useContext(ProjectsSourceContext);
  const overviews = useContext(OverviewSourceContext);
  const worktrees = createMemo(() => projects.listWorktrees(props.projectId));
  const overview = createMemo(() => overviews.getOverview(props.projectId));
  return (
    <ul class="wt-list">
      <For each={worktrees()}>
        {(worktree) => (
          <WorktreeEntry
            worktree={worktree}
            status={overview().worktreeStatus[worktree.id]}
          />
        )}
      </For>
    </ul>
  );
}

export function WorktreeTab(props: { project: Project }) {
  return (
    <TabPanel title={text.title}>
      <p class="muted">{text.text}</p>
      <Loading
        fallback={
          <p class="muted" role="status">
            {strings.page.worktrees.loading}
          </p>
        }
      >
        <WorktreeEntries projectId={props.project.id} />
      </Loading>
    </TabPanel>
  );
}
