import { For, Show, createSignal, onSettled } from "solid-js";
import type { JSX } from "@solidjs/web";
import {
  anchorFor,
  complete,
  lineLimit,
  lineNumber,
  pagesOf,
  type Anchor,
  type ChangeFile,
  type ChangeLine,
  type Comparison,
  type FilePage,
  type Side,
} from "./task-changes";
import { changesText as t } from "./task-changes-text";
import "./task-changes.css";

function fileName(file: ChangeFile) {
  if (file.status === "added") return file.new_path ?? t().missing;
  if (file.status === "deleted") return file.old_path ?? t().missing;
  if (file.status === "renamed" || file.old_path !== file.new_path)
    return `${file.old_path ?? t().missing} → ${file.new_path ?? t().missing}`;
  return file.new_path ?? t().missing;
}

const prefix = { add: "+ ", delete: "- ", context: "  ", hunk: "  " };

/** Files with their changed lines, a page at a time. */
export function FilePages<File extends ChangeFile>(props: {
  pages: FilePage<File>[];
  page: number;
  turn: (page: number) => void;
  /** What to say above a file's lines, or where it has none to show. */
  notes: (file: File) => string[];
  /** Names over the two columns of line numbers. */
  columns?: { old: string; new: string };
  gutter?: (file: File, line: ChangeLine, side: Side) => JSX.Element;
  /** A row that stands for a whole folder has no status of a file. */
  folder?: (file: File) => boolean;
}) {
  let heading: HTMLElement | undefined;
  function move(delta: number) {
    props.turn(
      Math.min(props.pages.length - 1, Math.max(0, props.page + delta)),
    );
    onSettled(() => heading?.focus());
  }
  const gutter = (file: File, line: ChangeLine, side: Side) =>
    props.gutter?.(file, line, side) ?? (
      <span>{lineNumber(file, line, side) ?? ""}</span>
    );

  return (
    <>
      <Show when={props.pages.length > 1}>
        <p tabindex="-1" ref={(element) => (heading = element)}>
          {t().page} {props.page + 1} / {props.pages.length}
        </p>
      </Show>
      <For each={props.pages[props.page]}>
        {({ file, lines }) => (
          <section class="tc-file">
            <h5 class="tc-scroll" tabindex="0">
              <Show when={!props.folder?.(file)}>{t()[file.status]} · </Show>
              <bdi translate="no">{fileName(file)}</bdi>
            </h5>
            <For each={props.notes(file)}>{(note) => <p>{note}</p>}</For>
            <Show when={!props.notes(file).length && !lines.length}>
              <p class="muted">{t().noLines}</p>
            </Show>
            <Show when={!file.binary && lines.length}>
              <div
                class="tc-lines tc-scroll"
                tabindex="0"
                role="group"
                aria-label={fileName(file)}
              >
                <Show when={props.columns}>
                  {(columns) => (
                    <div class="tc-row tc-label">
                      <span>{columns().old}</span>
                      <span>{columns().new}</span>
                      <span />
                    </div>
                  )}
                </Show>
                <For each={lines}>
                  {(line) => (
                    <div class="tc-row" data-kind={line.kind}>
                      {gutter(file, line, "old")}
                      {gutter(file, line, "new")}
                      <code translate="no">
                        {prefix[line.kind]}
                        {line.text.slice(0, lineLimit)}
                        <Show when={line.text.length > lineLimit}>
                          <strong> […] {t().shortened}</strong>
                        </Show>
                      </code>
                    </div>
                  )}
                </For>
              </div>
            </Show>
          </section>
        )}
      </For>
      <Show when={props.pages.length > 1}>
        <div class="tc-controls">
          <button type="button" disabled={!props.page} onClick={() => move(-1)}>
            {t().previous}
          </button>
          <button
            type="button"
            disabled={props.page + 1 >= props.pages.length}
            onClick={() => move(1)}
          >
            {t().next}
          </button>
        </div>
      </Show>
    </>
  );
}

// Both callers key this view by the loaded comparison. Pagination and
// acknowledgement therefore belong to exactly one immutable revision.
export function ChangesView(props: {
  comparison: Comparison;
  revisionId?: string;
  onComment?: (anchor: Anchor, opener: HTMLElement) => void;
  composing?: boolean;
  acknowledge?: () => void;
  inspected?: boolean;
}) {
  const { diff, branch } = props.comparison;
  const pages = pagesOf(diff);
  const [page, setPage] = createSignal(0);
  const [ambiguous, setAmbiguous] = createSignal(false);

  function gutter(file: ChangeFile, line: ChangeLine, side: Side) {
    const number = lineNumber(file, line, side);
    return (
      <Show
        when={props.onComment && number}
        fallback={<span>{number ?? ""}</span>}
      >
        <button
          type="button"
          aria-label={`${t().comment} · ${fileName(file)} · ${t()[side]} ${number}`}
          disabled={props.composing}
          onClick={(event) => {
            const anchor = anchorFor(props.comparison, file, line, side);
            setAmbiguous(!anchor);
            if (anchor) props.onComment?.(anchor, event.currentTarget);
          }}
        >
          {number}
        </button>
      </Show>
    );
  }

  return (
    <div class="tc-view">
      <div
        id={props.revisionId}
        class="tc-revision tc-scroll"
        tabindex="0"
        translate="no"
      >
        <bdi>{branch}</bdi>
        <div>
          {t().old} · {diff.base}
        </div>
        <div>
          {t().new} · {diff.head}
        </div>
      </div>
      <Show when={diff.truncated}>
        <p role="status">{t().truncated}</p>
      </Show>
      <Show when={!diff.files.length && !diff.truncated}>
        <p class="muted">{t().none}</p>
      </Show>
      <Show when={props.onComment && pages.length}>
        <p class="muted">{t().hint}</p>
      </Show>
      <Show when={ambiguous()}>
        <p role="alert">{t().stale}</p>
      </Show>
      <FilePages
        pages={pages}
        page={page()}
        turn={setPage}
        columns={{ old: t().old, new: t().new }}
        gutter={gutter}
        notes={(file) => [
          ...(file.truncated ? [t().truncated] : []),
          ...(file.binary ? [t().binary] : []),
        ]}
      />
      <Show when={props.acknowledge}>
        <Show when={complete(diff)} fallback={<p>{t().incomplete}</p>}>
          <button
            type="button"
            disabled={props.inspected || page() + 1 < pages.length}
            onClick={() => props.acknowledge?.()}
          >
            {props.inspected ? t().inspected : t().inspect}
          </button>
        </Show>
      </Show>
    </div>
  );
}
