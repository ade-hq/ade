// «Не сохранено в Git»: what the agent changed in a folder since its last
// commit, and below it the commits that are not handed in. The core reads the
// folder when the tab opens, another folder is chosen or the person asks;
// nothing tells that a file changed.
import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
} from "solid-js";
import { useCore } from "../core/parts";
import type { CoreClient } from "../ipc/client";
import type {
  Common_worktree_changes_result,
  Common_worktree_commits_result,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { FolderCommits } from "./FolderCommits";
import { FolderFiles, FolderGroup, short } from "./FolderGroup";
import { folderAccess, readFolder, readsCommits } from "./folder-changes";
import { folderText as t } from "./folder-changes-text";
import { createGroup, holdsForBoth, readInOrder } from "./folder-reads";
import { createShown } from "./shown";

const facts = (look: Common_worktree_changes_result) => [
  look.branch === null ? t().noBranch : t().branch(look.branch),
  look.head === null ? t().noCommit : t().commit(short(look.head)),
  t().read(strings.team.at(look.read_at)),
];

export function FolderChanges(props: {
  project: string;
  /** The folder's record, and the name the person knows it by. */
  worktree: string;
  folder: string;
}) {
  const core = useCore();
  if (!core) return null;
  const project = props.project;
  const [node, setNode] = createSignal<HTMLElement>();
  const shown = createShown(node);
  const worktree = createMemo(() => props.worktree);
  const changes = createGroup<Common_worktree_changes_result>(worktree);
  const commits = createGroup<Common_worktree_commits_result>(worktree);
  const [newCommit, setNewCommit] = createSignal(false);
  const connection = () => core.terminalClient();
  const reader = createMemo(() => (shown() ? connection() : undefined));
  const blocked = () => folderAccess(connection(), project);
  const problem = () => blocked() ?? changes.issue();
  /** A reason that holds for both groups stands once, in the first. */
  const withCommits = () => {
    const issue = problem();
    return (
      readsCommits(connection(), project) && !(issue && holdsForBoth(issue))
    );
  };
  /** Each folder's last commit at the previous look. */
  const heads = new Map<string, string | null>();
  let generation = 0;
  /** The last request about one folder, with the connection it went over. */
  let last:
    { client: CoreClient; id: string; end: Promise<unknown> } | undefined;

  function read(
    client: CoreClient,
    id: string,
    start: "changes" | "commits" = "changes",
  ) {
    const token = ++generation;
    const current = () => token === generation;
    changes.stop();
    // A button can be pressed while the other group is read: one at a time.
    const inTurn = <Look,>(
      request: (args: { worktree_id: string }) => Promise<Look>,
    ) => {
      const before =
        last?.client === client && last.id === `${id}?`
          ? last.end
          : Promise.resolve();
      const next = before.then(() => {
        if (!current()) throw new Error("Another read took over");
        return readFolder(request, id, current);
      });
      last = { client, id, end: next.catch(() => undefined) };
      return next;
    };
    const askCommits = readsCommits(client, project);
    if (askCommits) commits.start();
    void readInOrder(
      start,
      {
        changes: () => {
          changes.start();
          return inTurn((args) => client.request("worktree.changes", args));
        },
        commits: askCommits
          ? () => inTurn((args) => client.request("worktree.commits", args))
          : undefined,
      },
      {
        changes: (outcome) => {
          if ("look" in outcome) {
            const { head } = outcome.look;
            const before = heads.get(id);
            heads.set(id, head);
            setNewCommit(before !== undefined && before !== head);
          }
          changes.show(outcome);
        },
        commits: commits.show,
      },
      current,
      changes.look()?.head,
    ).then(() => {
      // The commits are not asked for after a reason that holds for both.
      if (current()) commits.stop();
    });
  }

  // What was read stays on the screen while the same folder is read again.
  createEffect(
    () => ({ client: reader(), id: worktree() }),
    ({ client, id }) => {
      generation++;
      changes.reset(id);
      commits.reset(id);
      if (client && !folderAccess(client, project)) read(client, id);
    },
  );
  onCleanup(() => generation++);

  const again = (start: "changes" | "commits") => () => {
    const client = connection();
    if (client) read(client, worktree(), start);
  };

  return (
    <>
      <FolderGroup
        class="folder-changes"
        title={t().title}
        folder={props.folder}
        group={changes}
        reading={t().loading}
        problem={problem()}
        refresh={blocked() ? undefined : again("changes")}
        mount={setNode}
      >
        {(look) => (
          <>
            <Show when={newCommit() && look.head}>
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
            <FolderFiles look={look} facts={facts(look)} />
          </>
        )}
      </FolderGroup>
      <Show when={withCommits()}>
        <FolderCommits
          folder={props.folder}
          group={commits}
          refresh={again("commits")}
        />
      </Show>
    </>
  );
}
