// «Новые коммиты»: what the commits in a folder changed together and nobody
// was given yet (core-ipc 4.4.11). A change goes from the group above to this
// one with a commit, and to the task's changes with the hand-in.
import { For } from "solid-js";
import type { Common_worktree_commits_result } from "../ipc/wire.generated";
import { strings } from "../strings";
import { FolderFiles, FolderGroup, short } from "./FolderGroup";
import { folderText } from "./folder-changes-text";
import type { Group } from "./folder-reads";

const t = () => folderText().commits;

function notes(look: Common_worktree_commits_result): string[] {
  if (look.head === null) return [t().noneYet];
  const handedIn = look.since === "handed_in";
  const text: string[] = [];
  if (look.base === look.head) {
    text.push(handedIn ? t().allHandedIn : t().none);
  } else {
    const empty = !look.files.length && !look.truncated;
    if (look.since === "last_commit") text.push(t().lastCommit);
    else if (!empty) {
      text.push(handedIn ? t().afterHandIn : t().notIn(look.target));
      if (look.includes_handed_in) text.push(t().withHandedIn);
    }
    if (empty) text.push(t().noFiles);
  }
  if (look.branch === null) text.push(t().detached);
  return text;
}

const facts = (look: Common_worktree_commits_result) => [
  t().count(look.commits),
  ...(look.base === null ? [] : [t().comparedWith(short(look.base))]),
  folderText().read(strings.team.at(look.read_at)),
];

export function FolderCommits(props: {
  folder: string;
  group: Group<Common_worktree_commits_result>;
  refresh: () => void;
}) {
  return (
    <FolderGroup
      class="folder-commits"
      title={t().title}
      folder={props.folder}
      group={props.group}
      reading={t().loading}
      problem={props.group.issue()}
      issues={{ slow: t().slow }}
      refresh={props.refresh}
    >
      {(look) => (
        <>
          <For each={notes(look)}>{(note) => <p>{note}</p>}</For>
          <FolderFiles look={look} facts={facts(look)} />
        </>
      )}
    </FolderGroup>
  );
}
