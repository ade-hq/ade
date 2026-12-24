// «Не сохранено в Git»: what the agent changed in a folder since its last
// commit. The core reads the folder when the tab opens, another folder is
// chosen or the person asks; nothing tells that a file changed.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
} from "solid-js";
import { useCore } from "../core/parts";
import type { CoreClient } from "../ipc/client";
import type {
  Common_WorktreeChange,
  Common_worktree_changes_result,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  cutList,
  folderAccess,
  folderIssue,
  isFolder,
  readFolder,
  type FolderIssue,
} from "./folder-changes";
import { folderText as t } from "./folder-changes-text";
import { createShown } from "./shown";
import { pagesOf } from "./task-changes";
import { changesText } from "./task-changes-text";
import { FilePages } from "./task-changes-view";

const short = (commit: string) => commit.slice(0, 10);

function issueText(issue: FolderIssue): string {
  const own: Partial<Record<FolderIssue, string>> = t().issues;
  const shared: Partial<Record<FolderIssue, string>> = changesText();
  return own[issue] ?? shared[issue] ?? changesText().readError;
}

function notes(file: Common_WorktreeChange): string[] {
  if (file.omitted === "folder") return [t().folder(file.count)];
  if (file.omitted) return [t()[file.omitted]];
  if (file.binary) return [t().binary];
  return file.truncated ? [t().cutFile] : [];
}

function Look(props: {
  look: Common_worktree_changes_result;
  folder: string;
  newCommit: boolean;
}) {
  const { look } = props;
  const pages = pagesOf(look);
  const [page, setPage] = createSignal(0);
  const facts = () => [
    look.branch === null ? t().noBranch : t().branch(look.branch),
    look.head === null ? t().noCommit : t().commit(short(look.head)),
    t().read(strings.team.at(look.read_at)),
  ];
  return (
    <div class="tc-view">
      <Show when={props.newCommit && look.head}>
        {(head) => <p role="status">{t().newCommit(short(head()))}</p>}
      </Show>
      <Show when={look.merging}>
        <p>{t().merging}</p>
      </Show>
      <p>
        {look.files.length || look.truncated
          ? t().note(props.folder)
          : t().none}
      </p>
      <p class="tc-facts">
        <For each={facts()}>{(fact) => <span>{fact}</span>}</For>
      </p>
      <Show when={cutList(look)}>
        {(cut) => <p>{t().cutList(cut().shown, cut().total)}</p>}
      </Show>
      <FilePages
        pages={pages}
        page={page()}
        turn={setPage}
        notes={notes}
        folder={isFolder}
      />
    </div>
  );
}

export function FolderChanges(props: {
  project: string;
  /** The folder's record, and the name the person knows it by. */
  worktree: string;
  folder: string;
}) {
  const core = useCore();
  if (!core) return null;
  const project = props.project;
  const title = createUniqueId();
  const [node, setNode] = createSignal<HTMLElement>();
  const shown = createShown(node);
  const [loading, setLoading] = createSignal(false);
  const [issue, setIssue] = createSignal<FolderIssue>();
  const [seen, setSeen] = createSignal<{
    look: Common_worktree_changes_result;
    newCommit: boolean;
  }>();
  const connection = () => core.terminalClient();
  const reader = createMemo(() => (shown() ? connection() : undefined));
  const worktree = createMemo(() => props.worktree);
  const blocked = () => folderAccess(connection(), project);
  const problem = () => blocked() ?? issue();
  /** Never an answer about another folder than the one named above it. */
  const answer = () => {
    const last = seen();
    return last?.look.worktree_id === worktree() ? last : undefined;
  };
  /** Each folder's last commit at the previous look. */
  const heads = new Map<string, string | null>();
  let generation = 0;

  function stop() {
    generation++;
    setLoading(false);
  }

  async function read(client: CoreClient, id: string) {
    const token = ++generation;
    const current = () => token === generation;
    setIssue(undefined);
    setLoading(true);
    try {
      const look = await readFolder(
        (args) => client.request("worktree.changes", args),
        id,
        current,
      );
      if (!current()) return;
      const before = heads.get(id);
      heads.set(id, look.head);
      setSeen({
        look,
        newCommit: before !== undefined && before !== look.head,
      });
    } catch (error) {
      if (!current()) return;
      setSeen(undefined);
      setIssue(folderIssue(error));
    } finally {
      if (current()) setLoading(false);
    }
  }

  // What was read stays on the screen while the same folder is read again.
  createEffect(
    () => ({ client: reader(), id: worktree() }),
    ({ client, id }) => {
      stop();
      setIssue(undefined);
      setSeen((last) => (last?.look.worktree_id === id ? last : undefined));
      if (client && !folderAccess(client, project)) void read(client, id);
    },
  );
  onCleanup(() => generation++);

  return (
    <section
      class="folder-changes tc"
      ref={setNode}
      aria-labelledby={title}
      aria-busy={loading() ? "true" : undefined}
    >
      <div class="tc-controls">
        {/* Always with the folder: another agent's changes look the same. */}
        <h4 id={title}>
          {t().title} · <bdi translate="no">{props.folder}</bdi>
        </h4>
        <Show when={!blocked()}>
          <button
            type="button"
            onClick={() => {
              const client = connection();
              if (client && !loading()) void read(client, worktree());
            }}
          >
            {t().refresh}
          </button>
        </Show>
      </div>
      <Show when={loading()}>
        <p role="status">{t().loading}</p>
      </Show>
      <Show when={problem()} keyed>
        {(key) => <p role="alert">{issueText(key)}</p>}
      </Show>
      <Show when={!problem() && answer()} keyed>
        {(last) => (
          <Look
            look={last.look}
            newCommit={last.newCommit}
            folder={props.folder}
          />
        )}
      </Show>
    </section>
  );
}
