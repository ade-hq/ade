// The «Worktree» tab on the real source: every worktree Git lists for the
// project, a new one from the default branch, and removal of a linked one.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import {
  type CoreActions,
  type Project,
  type Worktree,
} from "../data/projects-source";
import { CoreError } from "../ipc/client";
import { integer } from "../ipc/wire";
import type { Worktrees_BranchOutcome } from "../ipc/wire.generated";
import { strings } from "../strings";
import { terminalName } from "../terminal/agents";
import { useControlActions } from "./ApprovalRows";
import { rosterTone } from "./CoreRoster";
import { roleStateLabel } from "./RoleTabHeader";
import { TabPanel } from "../overview/TabPanel";
import { holdPlace } from "../shell/hold-place";
import { probe, timed } from "../ade-1238";
import { ChevronDown, PlusIcon } from "../shell/icons";
import { createdStillListed } from "./created-worktree";
import { keptBranch, type KeptBranch } from "./kept-branch";
import {
  BranchPicker,
  offersProjectBranches,
  type BranchChoice,
} from "./BranchPicker";
import {
  ErrorMessage,
  Progress,
  createAction,
  createAnswerView,
} from "./parts";
import {
  CleanupHistory,
  CleanupLine,
  FinishRemoval,
  WorktreePin,
  createCleanup,
  createOffer,
  type Cleanup,
} from "./WorktreeCleanup";
import {
  WorktreePeople,
  createFolderPeople,
  type FolderLinks,
  type FolderPeople,
  type FolderTaskRead,
} from "./WorktreePeople";
import { firstLine, notInGit } from "./worktree-cleanup";
import {
  byMade,
  createUnsaved,
  folderTitle,
  type Unsaved,
} from "./worktree-table";
import "./worktree-table.css";

const text = strings.core.worktrees;
const table = text.table;
const states = strings.page.worktrees.state;

/** The slug rule of core-ipc.md 4.1, checked again by the core. */
const slug = "[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?";

interface IgnoredFiles {
  digest: string;
  count: number;
  groups: { path: string; files: number }[];
  truncated: boolean;
}

function ignoredFiles(error: unknown): IgnoredFiles | undefined {
  if (!(error instanceof CoreError) || error.code !== "worktree_has_ignored")
    return;
  const { digest, count, groups, truncated } = error.payload.details;
  if (
    typeof digest !== "string" ||
    !/^[0-9a-f]{64}$/.test(digest) ||
    !integer(count, 1) ||
    !Array.isArray(groups) ||
    typeof truncated !== "boolean"
  )
    return;

  const listed: IgnoredFiles["groups"] = [];
  for (const group of groups as unknown[]) {
    if (
      typeof group !== "object" ||
      group === null ||
      !("path" in group) ||
      typeof group.path !== "string" ||
      !("files" in group) ||
      !integer(group.files, 1)
    )
      return;
    listed.push({ path: group.path, files: group.files });
  }
  return { digest, count, groups: listed, truncated };
}

interface RemovalConfirmation {
  deleteBranch: boolean;
  /** The person's own programs in the folder, when some are running there. */
  programs?: readonly string[];
  ignored?: IgnoredFiles;
}

/**
 * ADE-529: without a connection nothing here starts, and the message above the
 * page has already said why, so no error repeats it.
 */
const connected = (core: CoreActions) => core.terminalClient() !== undefined;

/** What every row shows of its people, its tasks and what keeps it. */
interface RowFacts {
  people: FolderPeople;
  links: FolderLinks;
  /** Undefined until the folder has answered. */
  unsaved: (id: string) => Unsaved | undefined;
  cleanup: Cleanup;
}

const tasksOf = (people: FolderPeople, id: string) => {
  const read = people.tasks();
  return read && read !== "failed" ? (read.get(id) ?? []) : [];
};

/** Who is in the folder in one line, or who was in it last. */
function WhoCell(props: { worktree: Worktree; people: FolderPeople }) {
  const actions = useControlActions();
  const now = createMemo(() => props.people.now(props.worktree.id));
  const here = () => [...(now()?.terminals ?? []), ...(now()?.elsewhere ?? [])];
  const last = createMemo(() =>
    now() && here().length === 0 ? props.people.last(props.worktree.id) : null,
  );
  const state = () => {
    const first = here()[0];
    if (!first?.agent) return;
    const recovery = actions()?.recovery(first.agent.role_id);
    return {
      tone: rosterTone(first, recovery),
      words: roleStateLabel(first, recovery),
    };
  };
  return (
    <span class="wt-row-who">
      <Show
        when={here()[0]}
        fallback={
          <span class="muted">
            {now() === null
              ? table.offline
              : last()
                ? table.last(last()!.title, strings.team.at(last()!.at))
                : table.nobody}
          </span>
        }
      >
        {(first) => (
          <>
            <span class="wt-row-name">
              {terminalName(first())}
              <Show when={here().length > 1}>
                {" "}
                <span class="muted">{table.more(here().length - 1)}</span>
              </Show>
            </span>
            <Show when={state()}>
              {(found) => (
                <span class="agent-state" data-tone={found().tone}>
                  <span class="state-dot" aria-hidden="true" />
                  <span>{found().words}</span>
                </span>
              )}
            </Show>
          </>
        )}
      </Show>
    </span>
  );
}

/** The row goes with its folder, so the tab says what became of the branch. */
interface Removals {
  onRemoving: () => void;
  onRemoved: (
    worktree: Worktree,
    branch: Worktrees_BranchOutcome | undefined,
  ) => void;
}

function WorktreeRow(
  props: { core: CoreActions; worktree: Worktree } & RowFacts & Removals,
) {
  const action = createAction(props.core);
  const answer = createAnswerView(action.error, action.running);
  const [confirmation, setConfirmation] = createSignal<RemovalConfirmation>();
  const [checking, setChecking] = createSignal(false);
  const ignoredWarning = createUniqueId();
  let removeButton: HTMLButtonElement | undefined;
  const [open, setOpen] = createSignal(false);
  const panelId = createUniqueId();
  const title = () =>
    folderTitle(props.worktree, tasksOf(props.people, props.worktree.id));
  const cleans = createOffer(props.core);
  const kept = () => props.cleanup.row(props.worktree.id);
  const why = () => {
    const row = kept();
    if (!row) return [];
    const lines = props.cleanup.why(row);
    return lines.length > 0
      ? lines
      : [text.cleanup.readyNote(row.folder.task_ids.length)];
  };
  // The core judges a folder again after a removal that it refused: then the
  // reason and the number beside it are of one answer.
  const unsaved = () => {
    const folder = kept()?.folder;
    return folder?.reason === "uncommitted" && !folder.partly_removed
      ? notInGit(folder)
      : props.unsaved(props.worktree.id);
  };
  const unsavedWords = () => {
    const count = unsaved();
    if (count === undefined) return "\u00a0";
    return count === null
      ? table.unknown
      : strings.overview.worktree.changes(count);
  };
  // Such a removal can only be finished.
  const cutOff = () => kept()?.folder.partly_removed === true;
  const removable = () =>
    !cutOff() &&
    props.worktree.location !== "main" &&
    (props.worktree.state === "ready" || props.worktree.state === "failed");

  // What a press on the removal found in its way: the terminals, each until it
  // ends, or the core's reason, until the core gives another one.
  const [inTheWay, setInTheWay] = createSignal<
    { terminals: readonly string[] } | { reason: string } | null
  >(null);
  const here = () => {
    const now = props.people.now(props.worktree.id);
    return [...(now?.terminals ?? []), ...(now?.elsewhere ?? [])];
  };
  const first = () => {
    const found = inTheWay();
    if (!found) return null;
    if ("terminals" in found) {
      const open = here().filter(({ id }) => found.terminals.includes(id));
      return open.length > 0
        ? text.first.terminals(open.map(terminalName))
        : null;
    }
    const folder = kept()?.folder;
    return folder?.reason === found.reason
      ? firstLine(folder, props.cleanup.names)
      : null;
  };

  const review = async () => {
    const terminals = here().map(({ id }) => id);
    setInTheWay(terminals.length > 0 ? { terminals } : null);
    if (terminals.length > 0) return;
    setChecking(true);
    await action.run(async () => {
      const { id, project_id } = props.worktree;
      const folder = await props.cleanup.judge(id);
      if (folder?.reason && firstLine(folder, props.cleanup.names)) {
        setInTheWay({ reason: folder.reason });
        return;
      }
      const listed = await props.core.reconcileWorktrees(project_id);
      const current = listed.find((worktree) => worktree.id === id);
      if (current)
        setConfirmation({
          deleteBranch:
            !!current.branch &&
            !!current.head &&
            current.head === current.base_commit,
          programs:
            folder?.reason === "outside_program"
              ? (folder.details.programs ?? [])
              : undefined,
        });
    }, "shown");
    setChecking(false);
  };

  const remove = async (confirmed: RemovalConfirmation) => {
    setConfirmation(undefined);
    // The row can be gone before the answer.
    const { core, worktree, onRemoving, onRemoved } = props;
    onRemoving();
    const done = await action.run(async (track) => {
      const branch = await core.removeWorktree(
        {
          worktreeId: worktree.id,
          confirmExternal: worktree.location === "external",
          deleteBranch: confirmed.deleteBranch,
          ignoredDigest: confirmed.ignored?.digest,
        },
        track,
      );
      onRemoved(worktree, branch);
    }, "shown");
    if (done) return;
    const ignored = ignoredFiles(action.error());
    if (ignored) {
      action.clear();
      setConfirmation({ deleteBranch: confirmed.deleteBranch, ignored });
    }
  };

  return (
    <li
      class="wt-item core-worktree"
      data-state={props.worktree.state}
      data-task={props.worktree.task ?? undefined}
      data-location={props.worktree.location}
      data-path={props.worktree.path}
      data-worktree={props.worktree.id}
      // Only a link that leads to this folder gives the row itself the focus
      // (ProjectPage): then the path and who was here are what it came for.
      onFocus={(event) => {
        const row = event.currentTarget;
        setOpen(true);
        onSettled(() => row.scrollIntoView({ block: "nearest" }));
      }}
    >
      <button
        type="button"
        class="quiet wt-row"
        aria-expanded={open() ? "true" : "false"}
        aria-controls={panelId}
        onClick={() => setOpen(!open())}
      >
        <span class="chevron" aria-hidden="true">
          <ChevronDown />
        </span>
        <span class="wt-row-task">
          <span class="wt-row-head">
            <span class="wt-row-title" title={title().words}>
              <Show when={props.worktree.location === "main"}>
                <span class="ov-tag">{table.main}</span>{" "}
              </Show>
              <Show when={title().key}>
                {(key) => (
                  <>
                    <span class="task-id" translate="no">
                      {key()}
                    </span>{" "}
                  </>
                )}
              </Show>
              <span class="wt-row-words">{title().words}</span>
              {/* The row looks as before: only read out. */}
              <Show when={props.cleanup.mark(props.worktree)}>
                {(mark) => <span class="visually-hidden">, {mark()}</span>}
              </Show>
              <Show when={title().more > 0}>
                {" "}
                <span class="muted">{table.more(title().more)}</span>
              </Show>
            </span>{" "}
            <span class="wt-row-marks">
              <Show when={props.worktree.location === "external"}>
                <span class="badge">
                  {strings.overview.worktreeTab.external}
                </span>
              </Show>
              <Show when={props.worktree.state !== "ready"}>
                <span class="badge" data-state={props.worktree.state}>
                  {states[props.worktree.state]}
                </span>
              </Show>
            </span>
          </span>
          {/* Its place is kept until the core has judged the folder. */}
          <Show when={cleans() && props.worktree.location !== "main"}>
            <span class="wt-row-why" title={why().join(" ")}>
              {why().join(" ") || "\u00a0"}
            </span>
          </Show>
        </span>
        <span
          class="wt-row-branch"
          title={props.worktree.branch ?? undefined}
          data-named={title().words === props.worktree.branch ? "" : undefined}
        >
          <Show
            when={props.worktree.branch}
            fallback={
              <span class="muted">{strings.page.worktrees.noBranch}</span>
            }
          >
            {(branch) => <span translate="no">{branch()}</span>}
          </Show>
        </span>
        <WhoCell worktree={props.worktree} people={props.people} />
        <span
          class="wt-row-unsaved"
          data-unsaved={unsaved() ? "" : undefined}
          data-clean={unsaved() === 0 ? "" : undefined}
          data-unread={unsaved() === null ? "" : undefined}
        >
          {unsavedWords()}
        </span>
      </button>
      <div id={panelId} class="wt-panel" hidden={!open()}>
        <span class="wt-path" translate="no">
          {props.worktree.path}
        </span>
        <Show when={props.worktree.branch}>
          {(branch) => (
            <div class="wt-line wt-panel-branch">
              <span class="wt-label">{table.columns.branch}</span>
              <span class="wt-text" translate="no">
                {branch()}
              </span>
            </div>
          )}
        </Show>
        <Show when={kept()}>
          {(row) => (
            <FinishRemoval
              core={props.core}
              cleanup={props.cleanup}
              row={row()}
            />
          )}
        </Show>
        <Show when={kept()?.folder.reason === "changed_since_close"}>
          <p>{text.checkChanges}</p>
        </Show>
        <WorktreePeople
          worktree={props.worktree}
          people={props.people}
          links={props.links}
        />
        <Show when={!cutOff()}>
          <WorktreePin core={props.core} worktree={props.worktree} />
        </Show>
        <Show when={removable() && !confirmation()}>
          <button
            type="button"
            class="quiet"
            aria-label={text.removeLabel(
              [
                props.cleanup.title(props.worktree),
                props.cleanup.mark(props.worktree),
              ]
                .filter(Boolean)
                .join(", "),
            )}
            disabled={action.running() || !connected(props.core)}
            ref={(button) => (removeButton = button)}
            onClick={() => void review()}
          >
            {text.remove}
          </button>
        </Show>
        <Show when={first()}>{(line) => <p role="status">{line()}</p>}</Show>
        <Show when={confirmation()}>
          {(draft) => (
            <div class="core-confirm" role="group" aria-label={text.remove}>
              <p
                tabindex="-1"
                aria-describedby={draft().ignored ? ignoredWarning : undefined}
                ref={(prompt) => queueMicrotask(() => prompt.focus())}
              >
                <Show
                  when={draft().programs}
                  fallback={text.confirm(props.worktree.path)}
                >
                  {(names) => text.confirmPrograms(names())}
                </Show>
              </p>
              <Show when={props.worktree.location === "external"}>
                <p>{text.external}</p>
              </Show>
              <Show when={draft().ignored}>
                {(ignored) => (
                  <>
                    <p id={ignoredWarning}>{text.ignored(ignored().count)}</p>
                    <ul class="core-ignored-files">
                      <For each={ignored().groups}>
                        {(item) => (
                          <li>
                            <code translate="no">{item.path}</code>
                            <Show when={item.files > 1}> ({item.files})</Show>
                          </li>
                        )}
                      </For>
                    </ul>
                    <Show when={ignored().truncated}>
                      <p>{text.ignoredTruncated}</p>
                    </Show>
                  </>
                )}
              </Show>
              <Show when={props.worktree.branch}>
                {(branch) => (
                  <label class="core-confirm-branch">
                    <input
                      type="checkbox"
                      checked={draft().deleteBranch}
                      onChange={(event) =>
                        setConfirmation({
                          ...draft(),
                          deleteBranch: event.currentTarget.checked,
                        })
                      }
                    />
                    <span>{text.deleteBranch(branch())}</span>
                  </label>
                )}
              </Show>
              <button
                type="button"
                disabled={action.running() || !connected(props.core)}
                onClick={() => void remove(draft())}
              >
                {draft().programs ? text.remove : text.confirmRemove}
              </button>
              <button
                type="button"
                class="quiet"
                onClick={() => {
                  setConfirmation(undefined);
                  queueMicrotask(() => removeButton?.focus());
                }}
              >
                {text.cancel}
              </button>
            </div>
          )}
        </Show>
        <Progress
          action={action}
          what={checking() ? text.reconciling : text.removing}
        />
        <Show when={connected(props.core) && action.error()}>
          {(error) => (
            <ErrorMessage error={error()} plain place={answer.place} />
          )}
        </Show>
      </div>
    </li>
  );
}

/**
 * The list as the core last published it, read at once. Only before the
 * core's first snapshot is there nothing known to show.
 */
function WorktreeList(
  props: {
    core: CoreActions;
    projectId: string;
    /** The Git reading in the background; not an error, not a spinner. */
    refreshing: boolean;
  } & RowFacts &
    Removals,
) {
  const known = createMemo(() => props.core.worktrees(props.projectId));
  const worktrees = createMemo(() => {
    const list = known();
    return list && byMade(list);
  });
  const [rows, setRows] = createSignal<HTMLUListElement>();
  createEffect(rows, (list) =>
    list
      ? holdPlace(
          list,
          ".wt-item",
          list.closest<HTMLElement>(".tab-panel") ?? undefined,
        )
      : undefined,
  );
  return (
    <Show
      when={worktrees()}
      fallback={
        <p class="muted" role="status">
          {strings.page.worktrees.loading}
        </p>
      }
    >
      {(list) => (
        <div class="wt-table">
          <div class="wt-columns" aria-hidden="true">
            <span class="wt-column-task">{table.columns.task}</span>
            <span>{table.columns.branch}</span>
            <span>{table.columns.who}</span>
            <span>{table.columns.unsaved}</span>
          </div>
          <ul
            class="core-worktree-list"
            ref={(element) => setRows(element)}
            aria-busy={props.refreshing ? "true" : undefined}
          >
            {/* The same row keeps its confirmation across the core's state updates. */}
            <For each={list()} keyed={(worktree) => worktree.id}>
              {(worktree) =>
                timed("rows", () => (
                  <WorktreeRow
                    core={props.core}
                    worktree={worktree()}
                    people={props.people}
                    links={props.links}
                    unsaved={props.unsaved}
                    cleanup={props.cleanup}
                    onRemoving={props.onRemoving}
                    onRemoved={props.onRemoved}
                  />
                ))
              }
            </For>
          </ul>
        </div>
      )}
    </Show>
  );
}

function CreateWorktree(props: {
  core: CoreActions;
  project: Project;
  id: string;
  open: boolean;
}) {
  const action = createAction(props.core);
  const answer = createAnswerView(action.error, action.running);
  const [task, setTask] = createSignal("");
  const [branch, setBranch] = createSignal("");
  const [base, setBase] = createSignal("");
  const [selected, setSelected] = createSignal<
    BranchChoice & { ref: string }
  >();
  const [preparing, setPreparing] = createSignal(false);
  const [missingBase, setMissingBase] = createSignal(false);
  const client = () => props.core.terminalClient();
  const picker = () => offersProjectBranches(client());
  const [created, setCreated] = createSignal<string | null>(null);
  const listed = () =>
    createdStillListed(created(), props.core.worktrees(props.project.id));
  const titleId = createUniqueId();
  const ids = {
    task: createUniqueId(),
    taskHint: createUniqueId(),
    branch: createUniqueId(),
    branchHint: createUniqueId(),
    base: createUniqueId(),
    baseError: createUniqueId(),
  };
  const baseValue = () =>
    (picker() ? selected()?.ref : base().trim()) ||
    (props.project.default_branch ?? "");

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const name = task().trim();
    if (!name || preparing()) return;
    if (!baseValue()) {
      setMissingBase(true);
      document.getElementById(ids.base)?.focus();
      return;
    }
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
      id={props.id}
      class="core-form wt-create"
      aria-labelledby={titleId}
      hidden={!props.open}
      onSubmit={(event) => void submit(event)}
    >
      <h4 id={titleId} class="visually-hidden">
        {text.createTitle}
      </h4>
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
        title={text.taskHint}
        value={task()}
        onInput={(event) => setTask(event.currentTarget.value)}
      />
      {/* ADE-73: the hints are the fields' tooltips and descriptions. */}
      <p id={ids.taskHint} class="visually-hidden">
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
        title={text.branchHint(task().trim())}
        placeholder={task().trim()}
        value={branch()}
        onInput={(event) => setBranch(event.currentTarget.value)}
      />
      <p id={ids.branchHint} class="visually-hidden">
        {text.branchHint(task().trim())}
      </p>
      <label for={ids.base}>{text.base}</label>
      <Show
        when={picker()}
        fallback={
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
        }
      >
        <BranchPicker
          id={ids.base}
          label={text.base}
          describedBy={missingBase() ? ids.baseError : undefined}
          client={client()}
          projectId={props.project.id}
          value={
            selected() ??
            (props.project.default_branch
              ? { name: props.project.default_branch, remote: null }
              : undefined)
          }
          disabled={action.running() || !connected(props.core)}
          onPick={(choice, ref) => {
            setMissingBase(false);
            setSelected({ ...choice, ref });
          }}
          onBusy={setPreparing}
        />
      </Show>
      <Show when={picker() && missingBase() && !baseValue()}>
        <p id={ids.baseError} class="failure" role="alert">
          {strings.core.branches.chooseBranch}
        </p>
      </Show>
      <Progress action={action} what={text.creating} />
      <Show when={listed()}>
        {(name) => (
          <p class="muted" role="status">
            {text.created(name())}
          </p>
        )}
      </Show>
      <div class="core-form-actions">
        <button
          type="submit"
          class="primary"
          disabled={preparing() || action.running() || !connected(props.core)}
        >
          {text.create}
        </button>
      </div>
      <Show when={connected(props.core) && action.error()}>
        {(error) => <ErrorMessage error={error()} plain place={answer.place} />}
      </Show>
    </form>
  );
}

/**
 * The Worktree tab's body on the real source. It shows the last list the
 * core published at once. Each time the tab opens or the connection comes
 * back, the core reads Git again (`worktree.list`) in the background, so a
 * checkout added or removed outside ADE shows in place; the subscription
 * carries every later change. Only a failed reading is shown; a running one
 * is not.
 */
export function CoreWorktreeTab(props: {
  core: CoreActions;
  project: Project;
  open: boolean;
  tasks: FolderTaskRead;
  links: FolderLinks;
}) {
  const reconcile = createAction(props.core);
  const people = createFolderPeople(
    props.core,
    () => props.project.id,
    () => props.open,
    () => props.tasks,
  );
  // ADE-73: the new worktree form opens from one button, out of the way of
  // the terminals.
  const [creating, setCreating] = createSignal(false);
  const [listed, setListed] = createSignal(0);
  const createId = createUniqueId();
  const projectId = createMemo(() => props.project.id);
  const reader = createMemo(() =>
    props.open ? props.core.terminalClient() : undefined,
  );
  createEffect(
    () => ({ projectId: projectId(), live: reader() !== undefined }),
    ({ projectId, live }) => {
      if (live)
        void reconcile.run(async () => {
          people.listed(await props.core.reconcileWorktrees(projectId));
          setListed((count) => count + 1);
        }, "shown");
    },
  );
  const cleans = createOffer(props.core);
  const cleanup = createCleanup({
    core: props.core,
    get projectId() {
      return props.project.id;
    },
    get listed() {
      return cleans() ? listed() : 0;
    },
    get tasks() {
      return props.tasks;
    },
    title: (worktree) => {
      const { key, words } = folderTitle(
        worktree,
        tasksOf(people, worktree.id),
      );
      return key ? `${key} ${words}` : words;
    },
  });
  const unsaved = createUnsaved(props.core, projectId, listed);
  // ADE-1238: the rows are built when the tab is first shown, and stay after
  // it with what a person left open in them. Before that nobody sees them, and
  // a thousand of them kept the page busy on every picture of the core.
  const shownOf = createMemo<string | null>((was) =>
    props.open || was === props.project.id ? props.project.id : null,
  );
  // ADE-685: until the next removal, or until the tab is left.
  const [kept, setKept] = createSignal<KeptBranch | null>(null);
  createEffect(
    () => (props.open ? projectId() : null),
    () => {
      setKept(null);
    },
  );
  return (
    <TabPanel title={strings.overview.worktreeTab.title}>
      <Show when={connected(props.core) && reconcile.error()}>
        {(error) => <ErrorMessage error={error()} plain />}
      </Show>
      <Show when={cleans()}>
        <CleanupLine
          core={props.core}
          cleanup={cleanup}
          onFolder={props.links.folder}
        />
      </Show>
      <Show when={kept()} keyed>
        {(branch) => (
          <div
            class="wt-branch-kept"
            role="status"
            tabindex="-1"
            // The row that was pressed is gone. Whoever went elsewhere stays there.
            ref={(line) =>
              queueMicrotask(() => {
                if (document.activeElement === document.body) line.focus();
              })
            }
          >
            <p>{branch.line}</p>
            <Show when={branch.detail}>
              {(detail) => (
                <p class="core-error-detail" translate="no">
                  {detail()}
                </p>
              )}
            </Show>
          </div>
        )}
      </Show>
      <Show
        when={
          probe.repair
            ? shownOf() === props.project.id
            : !probe.lazyRows || props.open
        }
      >
        <WorktreeList
          core={props.core}
          projectId={props.project.id}
          refreshing={reconcile.running()}
          people={people}
          links={props.links}
          unsaved={unsaved}
          cleanup={cleanup}
          onRemoving={() => setKept(null)}
          onRemoved={(worktree, branch) => {
            if (worktree.project_id === projectId())
              setKept(
                keptBranch(
                  branch,
                  worktree.branch,
                  props.project.default_branch !== null,
                ),
              );
          }}
        />
      </Show>
      <Show when={!props.project.sandbox}>
        <div class="wt-create-bar">
          <button
            type="button"
            class="quiet"
            aria-expanded={creating() ? "true" : "false"}
            aria-controls={createId}
            onClick={() => setCreating(!creating())}
          >
            <PlusIcon />
            {text.createTitle}
          </button>
        </div>
        <CreateWorktree
          core={props.core}
          project={props.project}
          id={createId}
          open={creating()}
        />
      </Show>
      <Show when={cleans()}>
        <CleanupHistory
          core={props.core}
          projectId={props.project.id}
          cleanup={cleanup}
          listed={listed()}
        />
      </Show>
    </TabPanel>
  );
}
