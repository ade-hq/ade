// The frame of the two groups about one folder: heading, button, the reason
// when nothing could be read, and the last answer.
import { For, Show, createSignal, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import type { Common_WorktreeChange } from "../ipc/wire.generated";
import { cutList, isFolder, type FolderIssue } from "./folder-changes";
import { folderText as t } from "./folder-changes-text";
import type { Group } from "./folder-reads";
import { pagesOf } from "./task-changes";
import { changesText } from "./task-changes-text";
import { FilePages } from "./task-changes-view";

export const short = (commit: string) => commit.slice(0, 10);

type Words = Partial<Record<FolderIssue, string>>;

function issueText(issue: FolderIssue, words: Words = {}): string {
  const own: Words = t().issues;
  const shared: Words = changesText();
  return words[issue] ?? own[issue] ?? shared[issue] ?? changesText().readError;
}

function notes(file: Common_WorktreeChange): string[] {
  if (file.omitted === "folder") return [t().folder(file.count)];
  if (file.omitted) return [t()[file.omitted]];
  if (file.binary) return [t().binary];
  return file.truncated ? [t().cutFile] : [];
}

/** What was read, when and against what, and then the files page by page. */
export function FolderFiles(props: {
  look: {
    files: Common_WorktreeChange[];
    total: number | null;
    truncated: boolean;
  };
  facts: string[];
}) {
  const { look } = props;
  const pages = pagesOf(look);
  const [page, setPage] = createSignal(0);
  return (
    <>
      <p class="tc-facts">
        <For each={props.facts}>{(fact) => <span>{fact}</span>}</For>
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
    </>
  );
}

export function FolderGroup<Look extends { worktree_id: string }>(props: {
  class: string;
  title: string;
  folder: string;
  group: Group<Look>;
  /** While it is read. */
  reading: string;
  /** Why nothing is shown, and the words that only this group has for it. */
  problem: FolderIssue | undefined;
  issues?: Words;
  /** Absent when reading again cannot help. */
  refresh?: () => void;
  mount?: (node: HTMLElement) => void;
  children: (look: Look) => JSX.Element;
}) {
  const title = createUniqueId();
  return (
    <section
      class={`${props.class} tc`}
      ref={(node: HTMLElement) => props.mount?.(node)}
      aria-labelledby={title}
      aria-busy={props.group.loading() ? "true" : undefined}
    >
      <div class="tc-controls">
        {/* Always with the folder: another agent's changes look the same. */}
        <h4 id={title}>
          {props.title} · <bdi translate="no">{props.folder}</bdi>
        </h4>
        <Show when={props.refresh}>
          <button
            type="button"
            onClick={() => {
              if (!props.group.loading()) props.refresh?.();
            }}
          >
            {t().refresh}
          </button>
        </Show>
      </div>
      <Show when={props.group.loading()}>
        <p role="status">{props.reading}</p>
      </Show>
      <Show when={props.problem} keyed>
        {(issue) => <p role="alert">{issueText(issue, props.issues)}</p>}
      </Show>
      <Show when={!props.problem && props.group.look()} keyed>
        {(look) => <div class="tc-view">{props.children(look)}</div>}
      </Show>
    </section>
  );
}
