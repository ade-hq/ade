// The line under a table's row that folds what belongs to it, and the panel it
// opens (ADE-933). Only the person's press folds or unfolds. The line keeps its
// height whatever it says, so a new number moves no row.
import { Show, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ChevronDown } from "../shell/icons";

export function RowFold(props: {
  open: boolean;
  /** Folded, the panel still has something that has to be seen. */
  keeps?: boolean;
  onToggle: () => void;
  /** Read before the words, since the button stands outside its row. */
  of: string;
  /** What the button says; with nothing to open there is none. */
  children: JSX.Element;
  /** What the line says after it; a button in it does its own thing. */
  facts?: JSX.Element;
  empty?: string;
  panel: () => JSX.Element;
}) {
  const panelId = createUniqueId();
  const factsId = createUniqueId();
  const shown = () => props.open || props.keeps === true;
  return (
    <>
      <div class="row-fold">
        <Show
          when={props.empty === undefined}
          fallback={<p class="muted">{props.empty}</p>}
        >
          <button
            type="button"
            class="quiet row-fold-toggle"
            aria-expanded={props.open ? "true" : "false"}
            aria-controls={panelId}
            aria-describedby={factsId}
            onClick={() => props.onToggle()}
          >
            <span class="chevron" aria-hidden="true">
              <ChevronDown />
            </span>
            <span class="row-fold-words">
              <span class="visually-hidden">{props.of} </span>
              {props.children}
            </span>
          </button>
          <span id={factsId} class="row-fold-facts">
            {props.facts}
          </span>
        </Show>
      </div>
      <div id={panelId} class="row-fold-panel" hidden={!shown()}>
        <Show when={shown()}>{props.panel()}</Show>
      </div>
    </>
  );
}
