// The «Worktree» tab on the real source: every worktree Git lists for the
// project, a new one from the default branch, and removal of a linked one.
import {
  For,
  Loading,
  Show,
  createMemo,
  createEffect,
  createSignal,
  createUniqueId,
  useContext,
} from "solid-js";
import {
  ProjectsSourceContext,
  type CoreActions,
  type Project,
  type Worktree,
} from "../data/projects-source";
import { folderName } from "../format";
import { strings } from "../strings";
import { TabPanel } from "../overview/TabPanel";
import { BranchIcon, FolderIcon } from "../shell/icons";
import { ErrorMessage, Progress, createAction, type Action } from "./parts";
import { ProjectTerminals } from "./ProjectTerminals";

const text = strings.core.worktrees;
const states = strings.page.worktrees.state;

/** The slug rule of core-ipc.md 4.1, checked again by the core. */
const slug = "[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?";

function WorktreeRow(props: {
  core: CoreActions;
  worktree: Worktree;
  action: Action;
}) {
  const action = props.action;
  const [confirming, setConfirming] = createSignal(false);
  const folder = () => folderName(props.worktree);
  const removable = () =>
    props.worktree.location !== "main" &&
    (props.worktree.state === "ready" || props.worktree.state === "failed");

  const remove = async () => {
    setConfirming(false);
    // The confirmation above names the path, so an external removal is confirmed.
    await action.run((track) =>
      props.core.removeWorktree(
        {
          worktreeId: props.worktree.id,
          confirmExternal: props.worktree.location === "external",
        },
        track,
      ),
    );
  };

  return (
    <li
      class="wt-entry core-worktree"
      data-state={props.worktree.state}
      data-task={props.worktree.task ?? undefined}
      data-location={props.worktree.location}
      data-path={props.worktree.path}
    >
      <span class="wt-folder" translate="no">
        <FolderIcon />
        <span>{folder()}</span>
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
          <span class="badge">{strings.overview.worktreeTab.external}</span>
        </Show>
        <Show when={props.worktree.state !== "ready"}>
          <span class="badge" data-state={props.worktree.state}>
            {states[props.worktree.state]}
          </span>
        </Show>
      </span>
      <span class="wt-path" translate="no">
        {props.worktree.path}
      </span>
      <Show when={removable() && !confirming()}>
        <button
          type="button"
          class="quiet"
          aria-label={text.removeLabel(folder())}
          disabled={action.running()}
          onClick={() => setConfirming(true)}
        >
          {text.remove}
        </button>
      </Show>
      <Show when={confirming()}>
        <div class="core-confirm" role="group" aria-label={text.remove}>
          <Show when={props.worktree.location === "external"}>
            <p>{text.external(props.worktree.path)}</p>
          </Show>
          <p>{text.confirm(props.worktree.path, props.worktree.branch)}</p>
          <button type="button" onClick={() => void remove()}>
            {text.confirmRemove}
          </button>
          <button
            type="button"
            class="quiet"
            onClick={() => setConfirming(false)}
          >
            {text.cancel}
          </button>
        </div>
      </Show>
      <Progress action={action} what={text.removing} />
      <Show when={action.error()}>
        {(error) => <ErrorMessage error={error()} />}
      </Show>
    </li>
  );
}

function WorktreeList(props: { core: CoreActions; projectId: string }) {
  const source = useContext(ProjectsSourceContext);
  const worktrees = createMemo(() => source.listWorktrees(props.projectId));
  // A row is drawn anew for each update of its worktree (`removing`, back to
  // `ready`); its removal's progress and error outlive the row.
  const actions = new Map<string, Action>();
  const actionFor = (id: string) => {
    let action = actions.get(id);
    if (!action) {
      action = createAction(props.core);
      actions.set(id, action);
    }
    return action;
  };
  return (
    <ul class="wt-list core-worktree-list">
      <For each={worktrees()}>
        {(worktree) => (
          <WorktreeRow
            core={props.core}
            worktree={worktree}
            action={actionFor(worktree.id)}
          />
        )}
      </For>
    </ul>
  );
}

function CreateWorktree(props: { core: CoreActions; project: Project }) {
  const action = createAction(props.core);
  const [task, setTask] = createSignal("");
  const [branch, setBranch] = createSignal("");
  const [base, setBase] = createSignal("");
  const [created, setCreated] = createSignal<string | null>(null);
  const titleId = createUniqueId();
  const ids = {
    task: createUniqueId(),
    taskHint: createUniqueId(),
    branch: createUniqueId(),
    branchHint: createUniqueId(),
    base: createUniqueId(),
  };
  const baseValue = () => base().trim() || (props.project.default_branch ?? "");

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const name = task().trim();
    if (!name || !baseValue()) return;
    setCreated(null);
    const done = await action.run((track) =>
      props.core.createWorktree(
        {
          projectId: props.project.id,
          task: name,
          branch: branch().trim() || name,
          base: baseValue(),
        },
        track,
      ),
    );
    if (done) {
      setCreated(name);
      setTask("");
      setBranch("");
    }
  };

  return (
    <form
      class="core-form"
      aria-labelledby={titleId}
      onSubmit={(event) => void submit(event)}
    >
      <h4 id={titleId}>{text.createTitle}</h4>
      <label for={ids.task}>{text.task}</label>
      <input
        id={ids.task}
        name="task"
        type="text"
        required
        pattern={slug}
        maxlength={64}
        autocomplete="off"
        spellcheck={false}
        translate="no"
        aria-describedby={ids.taskHint}
        value={task()}
        onInput={(event) => setTask(event.currentTarget.value)}
      />
      <p id={ids.taskHint} class="muted">
        {text.taskHint}
      </p>
      <label for={ids.branch}>{text.branch}</label>
      <input
        id={ids.branch}
        name="branch"
        type="text"
        autocomplete="off"
        spellcheck={false}
        translate="no"
        aria-describedby={ids.branchHint}
        placeholder={task().trim()}
        value={branch()}
        onInput={(event) => setBranch(event.currentTarget.value)}
      />
      <p id={ids.branchHint} class="muted">
        {text.branchHint(task().trim())}
      </p>
      <label for={ids.base}>{text.base}</label>
      <input
        id={ids.base}
        name="base"
        type="text"
        required={!props.project.default_branch}
        autocomplete="off"
        spellcheck={false}
        translate="no"
        placeholder={props.project.default_branch ?? ""}
        value={base()}
        onInput={(event) => setBase(event.currentTarget.value)}
      />
      <Progress action={action} what={text.creating} />
      <Show when={created()}>
        {(name) => (
          <p class="muted" role="status">
            {text.created(name())}
          </p>
        )}
      </Show>
      <Show when={action.error()}>
        {(error) => <ErrorMessage error={error()} />}
      </Show>
      <div class="core-form-actions">
        <button type="submit" class="primary" disabled={action.running()}>
          {text.create}
        </button>
      </div>
    </form>
  );
}

/**
 * The Worktree tab's body on the real source. Each time the tab opens, the
 * core reads Git again (`worktree.list`), so a checkout added or removed
 * outside ADE shows; the subscription carries every later change.
 */
export function CoreWorktreeTab(props: {
  core: CoreActions;
  project: Project;
  open: boolean;
}) {
  const reconcile = createAction(props.core);
  createEffect(
    () => (props.open ? props.project.id : null),
    (projectId) => {
      if (projectId)
        void reconcile.run(() => props.core.reconcileWorktrees(projectId));
    },
  );
  return (
    <TabPanel title={strings.overview.worktreeTab.title}>
      <Progress action={reconcile} what={text.reconciling} />
      <Show when={reconcile.error()}>
        {(error) => <ErrorMessage error={error()} />}
      </Show>
      <Loading
        fallback={
          <p class="muted" role="status">
            {strings.page.worktrees.loading}
          </p>
        }
      >
        <WorktreeList core={props.core} projectId={props.project.id} />
      </Loading>
      <CreateWorktree core={props.core} project={props.project} />
      <Show when={props.open}>
        <ProjectTerminals core={props.core} projectId={props.project.id} />
      </Show>
    </TabPanel>
  );
}
