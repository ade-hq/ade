// The command palette (ADE-281): every action of the registry, found by
// what it does or by the project or agent it acts on. An action that cannot
// run now stays in the list with its reason and, where there is one, the
// way to fix it. On a phone it is a sheet over the lower part of the screen.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import { aboveKeyboard } from "../keyboard";
import { beginArrival } from "../../actions/arrival";
import type { ActionContext } from "../../actions/context";
import { recentId } from "../../actions/recent";
import { actionEntry } from "../../actions/registry";
import type { ActionId, ActionState, Target } from "../../actions/types";
import { ChevronLeft } from "../../components/icons";
import { strings } from "../../strings";
import { SearchIcon } from "../icons";
import { requireFreshEnter } from "../press";
import {
  flatRows,
  paletteGroups,
  scopesOf,
  viewTitle,
  type GroupId,
  type Row,
  type Scope,
  type View,
} from "./results";
import { PaletteRow } from "./rows";
import "./palette.css";

const text = strings.actions;
const shell = strings.shell.palette;

/** The fix a disabled row offers, with its label; none when it has none. */
function fixOf(ctx: ActionContext, state: ActionState) {
  if (state.kind !== "unavailable" || !state.fix) return undefined;
  const entry = actionEntry(state.fix.id);
  if (!entry) return undefined;
  return {
    entry,
    target: state.fix.target,
    label: entry.paletteLabel(state.fix.target, ctx),
    key: recentId(entry.id, state.fix.target),
  };
}

function rowKey(ctx: ActionContext, row: Row): string {
  const { state, target } = row;
  const fix = state.kind === "unavailable" ? state.fix : undefined;
  const run =
    row.id === "project.run" && target?.kind === "project"
      ? ctx.projectRun(target.projectId)
      : null;
  // The same project action can start another revision or stop a new run.
  // A change in availability or recovery action also ends the old press.
  return JSON.stringify([
    row.key,
    state.kind,
    fix && recentId(fix.id, fix.target),
    run && typeof run === "object"
      ? [run.revision, run.live, run.runId, run.confirmed]
      : run,
  ]);
}

function keyedRows(ctx: ActionContext, rows: readonly Row[]) {
  const seen = new Set<string>();
  const duplicates = new Set<string>();
  const items = rows.map((row) => {
    const key = rowKey(ctx, row);
    if (seen.has(key)) duplicates.add(key);
    seen.add(key);
    return { key, row };
  });
  // Stored recents, for example, can contain the same action twice. Give
  // each ambiguous row its own key for this render so neither claims a press.
  return items.map((item) => ({
    row: item.row,
    key: duplicates.has(item.key) ? item : item.key,
  }));
}

export function Palette(props: {
  id: string;
  /** Each new value asks the palette to open; 0 is no ask yet. */
  asked: number;
  ctx: ActionContext;
  onShow: () => void;
  record: (id: ActionId, target: Target) => void;
  /** The query typed in the search view, for the core's tasks and mail. */
  onQuery?: (query: string) => void;
}) {
  const labelId = createUniqueId();
  const resultsId = createUniqueId();
  const reasonId = createUniqueId();
  const optionId = (index: number) => `${resultsId}-${index}`;
  const [query, setQuery] = createSignal("");
  const [scope, setScope] = createSignal<Scope>("all");
  const [view, setView] = createSignal<View>({ kind: "search" });
  const [expanded, setExpanded] = createSignal<ReadonlySet<GroupId>>(new Set());
  const [index, setIndex] = createSignal(0);
  const [announced, setAnnounced] = createSignal("");
  const phone = () => props.ctx.surface === "phone";
  // Whether the dialog is open, kept with it: the dialog's close event comes
  // after close() returns, so the dialog, not a flag that waits for that
  // event, decides whether an ask opens it (review B15).
  const [shown, setShown] = createSignal(false);
  const groups = createMemo(() =>
    shown()
      ? paletteGroups(props.ctx, query(), scope(), view(), expanded()).filter(
          (group) => group.rows.length > 0,
        )
      : [],
  );
  const rows = createMemo(() => flatRows(groups()));
  const positions = createMemo(
    () => new Map<Row, number>(rows().map((row, at) => [row, at])),
  );
  const current = () => {
    const list = rows();
    return list[Math.min(index(), list.length - 1)];
  };
  const currentIndex = () => Math.min(index(), rows().length - 1);
  let dialog: HTMLDialogElement | undefined;
  let input: HTMLInputElement | undefined;
  let results: HTMLDivElement | undefined;

  const reset = (next: View) => {
    setView(next);
    setQuery("");
    setExpanded(new Set<GroupId>());
    setIndex(0);
    setAnnounced("");
    if (input) input.value = "";
    if (results) results.scrollTop = 0;
    props.onQuery?.("");
  };

  createEffect(
    () => props.asked,
    (asked) => {
      if (!asked || !dialog || dialog.open) return;
      setScope("all");
      reset({ kind: "search" });
      setShown(true);
      props.onShow();
      dialog.showModal();
      input?.focus();
    },
  );

  // A phone's keyboard takes the lower part of the screen: the sheet sits
  // above it, so the field and the chosen row stay in view.
  onSettled(() => aboveKeyboard(() => dialog));

  const close = () => {
    dialog?.close();
    setShown(false);
  };

  const show = (at: number) => {
    setIndex(at);
    document.getElementById(optionId(at))?.scrollIntoView({ block: "nearest" });
  };

  const openActions = (row: Row) => {
    if (row.kind === "step" && row.id)
      reset({
        kind: "step",
        id: row.id,
        label: row.label,
        focusAccount: row.focusAccount,
      });
    else if (row.target && (row.kind === "action" || row.kind === "all"))
      reset({ kind: "actions", noun: row.target });
    input?.focus();
  };

  const say = (line: string) => {
    // The same reason twice is still read: the region changes first.
    setAnnounced("");
    queueMicrotask(() => setAnnounced(line));
  };

  const run = (
    id: ActionId,
    target: Target,
    focusAccount?: true,
    enterDownAt?: number,
  ) => {
    const entry = actionEntry(id);
    if (!entry) return;
    close();
    props.record(id, target);
    // What the action opens on another tab is the palette's arrival: it
    // takes the focus there without a scroll, and what the action started
    // carries its ticket (arrival.ts).
    beginArrival(id === "role.start" ? enterDownAt : undefined).act(() => {
      if (focusAccount && target.kind === "role")
        props.ctx.do.roleAction(
          target.projectId,
          target.roleId,
          "role.changeAccount",
        );
      else entry.run(props.ctx, target);
    });
  };

  const choose = (row: Row | undefined, enterDownAt?: number) => {
    if (!row) return;
    if (row.kind === "more") {
      const group = row.group;
      if (group) setExpanded((open) => new Set([...open, group]));
      return;
    }
    if (row.kind === "step" || row.kind === "all") {
      openActions(row);
      return;
    }
    if (row.kind === "note") {
      say(
        row.state.kind === "ready"
          ? (row.state.detail ?? "")
          : row.state.reason,
      );
      return;
    }
    if (!row.id || !row.target) return;
    if (row.state.kind !== "ready") {
      const fix = fixOf(props.ctx, row.state);
      if (fix) run(fix.entry.id, fix.target, undefined, enterDownAt);
      else say(row.state.reason);
      return;
    }
    run(row.id, row.target, row.focusAccount, enterDownAt);
  };

  const back = () => {
    reset({ kind: "search" });
    input?.focus();
  };

  const onKey = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    const count = rows().length;
    const row = current();
    switch (event.key) {
      case "Enter":
        event.preventDefault();
        choose(row, performance.now());
        return;
      case "ArrowDown":
      case "ArrowUp":
        if (!count) return;
        event.preventDefault();
        show(
          (currentIndex() + (event.key === "ArrowDown" ? 1 : -1) + count) %
            count,
        );
        return;
      case "ArrowRight":
      case "Tab": {
        const atEnd = !input || input.selectionStart === input.value.length;
        if (
          event.shiftKey ||
          !row?.noun ||
          (event.key === "ArrowRight" && !atEnd)
        )
          return;
        event.preventDefault();
        openActions(row);
        return;
      }
      case "ArrowLeft":
      case "Backspace":
        if (view().kind === "search" || query()) return;
        event.preventDefault();
        back();
        return;
    }
  };

  const fix = () => {
    const row = current();
    return row ? fixOf(props.ctx, row.state) : undefined;
  };
  const reason = () => {
    const state = current()?.state;
    return state && state.kind !== "ready" ? state.reason : undefined;
  };
  const empty = () => rows().length === 0;

  return (
    <dialog
      id={props.id}
      class="command-palette"
      aria-labelledby={labelId}
      data-phone={phone() ? "" : undefined}
      ref={(element) => {
        dialog = element;
        requireFreshEnter(element);
      }}
      // A close event of an earlier closing can come after a new ask has
      // opened the dialog again.
      onClose={() => {
        if (!dialog?.open) setShown(false);
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) close();
      }}
    >
      <div class="command-palette-body">
        <div class="palette-grab" aria-hidden="true" />
        <div class="command-palette-heading">
          <h2 id={labelId}>{shell.title}</h2>
          <button type="button" class="ov-button quiet" onClick={close}>
            {shell.close}
          </button>
        </div>
        <Show when={view().kind !== "search"}>
          <div class="palette-crumbs">
            <button type="button" class="quiet palette-back" onClick={back}>
              <ChevronLeft />
              {text.back}
            </button>
            <span class="palette-crumb">{viewTitle(props.ctx, view())} ›</span>
          </div>
        </Show>
        <div class="palette-field">
          <SearchIcon />
          <input
            ref={(element) => (input = element)}
            type="text"
            role="combobox"
            aria-label={shell.search}
            aria-controls={resultsId}
            aria-expanded="true"
            aria-autocomplete="list"
            aria-activedescendant={
              current() ? optionId(currentIndex()) : undefined
            }
            aria-describedby={reason() ? reasonId : undefined}
            placeholder={text.placeholder}
            autocomplete="off"
            enterkeyhint="go"
            spellcheck={false}
            onInput={(event) => {
              setQuery(event.currentTarget.value);
              if (view().kind === "search")
                props.onQuery?.(event.currentTarget.value);
              setExpanded(new Set<GroupId>());
              setIndex(0);
              if (results) results.scrollTop = 0;
            }}
            onKeyDown={onKey}
          />
          <kbd class="palette-esc" aria-hidden="true" data-keys="Esc" />
        </div>
        <Show when={view().kind === "search"}>
          <div
            class="palette-scopes"
            role="group"
            aria-label={text.scopes.label}
          >
            <For each={scopesOf(props.ctx)}>
              {(each) => (
                <button
                  type="button"
                  class="palette-scope"
                  aria-pressed={scope() === each ? "true" : "false"}
                  onClick={() => {
                    setScope(each);
                    setExpanded(new Set<GroupId>());
                    setIndex(0);
                    input?.focus();
                  }}
                >
                  {text.scopes[each]}
                </button>
              )}
            </For>
          </div>
        </Show>
        <div
          class="command-palette-results"
          role="listbox"
          id={resultsId}
          aria-label={shell.title}
          ref={(element) => (results = element)}
        >
          <For each={groups()} keyed={(group) => group.id}>
            {(group) => {
              const headingId = createUniqueId();
              const items = createMemo(() =>
                keyedRows(props.ctx, group().rows),
              );
              return (
                <div
                  role="group"
                  class="palette-group"
                  aria-labelledby={group().title ? headingId : undefined}
                  data-group={group().id}
                >
                  <Show when={group().title}>
                    <div class="palette-group-title" id={headingId}>
                      {group().title}
                    </div>
                  </Show>
                  <For each={items()} keyed={(item) => item.key}>
                    {(item) => {
                      const row = () => item().row;
                      const at = () => positions().get(row()) ?? -1;
                      return (
                        <PaletteRow
                          row={row()}
                          id={optionId(at())}
                          selected={at() === currentIndex()}
                          platform={props.ctx.platform}
                          hints={!phone()}
                          onChoose={() => {
                            const next = row();
                            const position = positions().get(next);
                            if (!dialog?.open || position === undefined) return;
                            setIndex(position);
                            choose(next);
                            if (dialog?.open) input?.focus();
                          }}
                          onHover={() => {
                            const position = at();
                            if (position >= 0) setIndex(position);
                          }}
                          onActions={() => {
                            const next = row();
                            if (dialog?.open && positions().has(next))
                              openActions(next);
                          }}
                        />
                      );
                    }}
                  </For>
                </div>
              );
            }}
          </For>
        </div>
        <Show when={empty() && query().trim()}>
          <p class="muted palette-status" role="status">
            {text.nothing(query().trim())}
          </p>
        </Show>
        <Show
          when={
            !query().trim() && view().kind === "search" && scope() === "all"
          }
        >
          <p class="muted palette-hint">{text.hint}</p>
        </Show>
        {/* The reason is drawn once, in its row; the field reads it, and
            the way out has its button. */}
        <Show when={reason()}>
          {(why) => (
            <span id={reasonId} class="visually-hidden">
              {why()}
            </span>
          )}
        </Show>
        <Show
          when={fix()?.key}
          keyed
          fallback={
            <div class="palette-foot" aria-hidden="true">
              <Show
                when={view().kind === "search"}
                fallback={
                  <>
                    <span>
                      <kbd data-keys="←" />
                      {text.footer.back}
                    </span>
                    <span>
                      <kbd data-keys="Enter" />
                      {text.footer.open}
                    </span>
                  </>
                }
              >
                <span>
                  <kbd data-keys="↑" />
                  <kbd data-keys="↓" />
                  {text.footer.select}
                </span>
                <span>
                  <kbd data-keys="Enter" />
                  {text.footer.open}
                </span>
                <span>
                  <kbd data-keys="→" />
                  <kbd data-keys="Tab" />
                  {text.footer.actions}
                </span>
              </Show>
              <span>
                <kbd data-keys="Esc" />
                {text.footer.close}
              </span>
            </div>
          }
        >
          {(key) => (
            <div class="palette-foot palette-why">
              <button
                type="button"
                class="primary palette-fix"
                onClick={() => {
                  const found = fix();
                  if (dialog?.open && found?.key === key)
                    run(found.entry.id, found.target);
                }}
              >
                <kbd data-keys="Enter" aria-hidden="true" />
                {fix()?.label}
              </button>
            </div>
          )}
        </Show>
        <p class="visually-hidden" role="status" aria-live="polite">
          {announced()}
        </p>
      </div>
    </dialog>
  );
}
