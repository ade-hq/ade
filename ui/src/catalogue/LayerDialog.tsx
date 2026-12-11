// The layer dialog (homes.md 1.5): the file ADE would create in his Rulesync
// folder and its exact content, the conditions under which ADE creates it
// itself, the line and its assumptions when he adds it himself, the note on
// removed items, and «Отключить слой».
import { For, Show, createUniqueId } from "solid-js";
import { useNotice } from "../shell/notice";
import { StatusGlyph } from "../shell/icons";
import { strings } from "../strings";
import type { CatalogueSource } from "./demo";
import { conditions, writable, type Blocker, type Layer } from "./model";
import { openAtTop } from "./parts";

const text = strings.catalogue.layer;

function blockerText(blocker: Blocker): string {
  switch (blocker.kind) {
    case "no_root_key":
    case "invalid_roots":
    case "existing_local_file":
    case "version_unknown":
    case "layer_named":
      return text.blocker[blocker.kind];
    case "relative_entry":
      return text.blocker.relative_entry(blocker.entry);
    case "second_base_file":
      return text.blocker.second_base_file(blocker.file);
    case "global_key":
      return text.blocker.global_key(blocker.file === "local");
    case "version_below":
      return text.blocker.version_below(blocker.version);
  }
}

/** Opens the dialog; `then` runs after the owner decided, not after a cancel. */
export type OpenLayer = (then?: () => void) => void;

export function LayerDialog(props: {
  source: CatalogueSource;
  bind: (open: OpenLayer) => void;
}) {
  const notice = useNotice();
  const titleId = createUniqueId();
  const textId = createUniqueId();
  let dialog: HTMLDialogElement | undefined;
  let then: (() => void) | undefined;
  let opener: Element | null = null;

  props.bind((next) => {
    then = next;
    opener = document.activeElement;
    if (dialog) openAtTop(dialog);
  });

  const decide = (act: () => void) => {
    act();
    const next = then;
    then = undefined;
    dialog?.close();
    next?.();
  };

  const copy = async (line: string) => {
    try {
      await navigator.clipboard.writeText(line);
      notice.say(text.copied);
    } catch {
      notice.say(text.copyFailed);
    }
  };

  return (
    <dialog
      class="team-dialog catalogue-dialog"
      aria-labelledby={titleId}
      aria-describedby={textId}
      data-layer-dialog
      ref={(element) => (dialog = element)}
      onClose={() => {
        then = undefined;
        const back = opener;
        opener = null;
        if (back instanceof HTMLElement && back.isConnected) back.focus();
      }}
    >
      <Show when={props.source.state.layer}>
        {(layer) => (
          <LayerBody
            layer={layer()}
            titleId={titleId}
            textId={textId}
            onCopy={(line) => void copy(line)}
            onWrite={() => decide(props.source.actions.writeLayer)}
            onShown={() => decide(props.source.actions.showLayer)}
            onDisable={() => decide(props.source.actions.disableLayer)}
            onCancel={() => dialog?.close()}
          />
        )}
      </Show>
    </dialog>
  );
}

function LayerBody(props: {
  layer: Layer;
  titleId: string;
  textId: string;
  onCopy: (line: string) => void;
  onWrite: () => void;
  onShown: () => void;
  onDisable: () => void;
  onCancel: () => void;
}) {
  const canWrite = () => writable(props.layer);
  const off = () => props.layer.state === "off";
  const shown = () => props.layer.state === "shown";
  const written = () => props.layer.state === "written";
  /** He adds the line himself: ADE may not, or he said he would. */
  const manual = () => shown() || (off() && !canWrite());
  return (
    <div class="team-dialog-body catalogue-dialog-body">
      <h4 id={props.titleId} tabindex="-1" data-dialog-title>
        {text.title}
      </h4>
      <p id={props.textId}>{text.text}</p>
      <p class="muted" data-layer-state={props.layer.state}>
        {text.state[props.layer.state]}
      </p>

      <Show when={!written()}>
        <div class="catalogue-conditions">
          <p>{text.conditions}</p>
          <ul>
            <For each={conditions(props.layer)}>
              {(condition) => (
                <li
                  data-condition={condition.id}
                  data-ok={condition.blockers.length === 0 ? "" : undefined}
                >
                  <StatusGlyph
                    status={
                      condition.blockers.length === 0 ? "passed" : "failed"
                    }
                  />
                  <span>
                    <span>{text.condition[condition.id]}</span>
                    <For each={condition.blockers}>
                      {(blocker) => (
                        <span class="muted" data-blocker={blocker.kind}>
                          {blockerText(blocker)}
                        </span>
                      )}
                    </For>
                  </span>
                </li>
              )}
            </For>
          </ul>
        </div>
        <Show when={!canWrite()}>
          <p data-layer-manual>{text.manual}</p>
        </Show>
      </Show>

      <div class="catalogue-file">
        <span class="muted">{manual() ? text.fileManual : text.file}</span>
        <code translate="no">{props.layer.line.local_file}</code>
        <pre translate="no">{props.layer.line.content}</pre>
        <Show when={manual()}>
          <p class="muted">
            {text.assumes(
              props.layer.line.base_file,
              props.layer.line.working_folder,
            )}
          </p>
          <button
            type="button"
            class="quiet"
            onClick={() => props.onCopy(props.layer.line.content)}
          >
            {text.copy}
          </button>
        </Show>
      </div>

      <p class="team-dialog-note">{text.removed}</p>
      <Show when={!off() && props.layer.remnants.length > 0}>
        <div class="catalogue-remnants">
          <p class="team-dialog-note">{text.remnants}</p>
          <ul>
            <For each={props.layer.remnants}>
              {(remnant) => (
                <li>
                  <code translate="no">{remnant.path}</code>
                  <Show when={remnant.folded}>
                    <span class="muted"> ({text.folded})</span>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </div>
      </Show>

      <Show
        when={!off()}
        fallback={
          <div class="team-dialog-actions">
            <button type="button" class="quiet" onClick={props.onCancel}>
              {text.cancel}
            </button>
            <Show
              when={canWrite()}
              fallback={
                <button
                  type="button"
                  class="team-confirm"
                  onClick={props.onShown}
                >
                  {text.shown}
                </button>
              }
            >
              <button type="button" onClick={props.onShown}>
                {text.shown}
              </button>
              <button
                type="button"
                class="team-confirm"
                onClick={props.onWrite}
              >
                {text.write}
              </button>
            </Show>
          </div>
        }
      >
        <p class="team-dialog-note">{text.disableText}</p>
        <div class="team-dialog-actions">
          <button type="button" class="quiet" onClick={props.onCancel}>
            {text.close}
          </button>
          <button
            type="button"
            class="team-confirm"
            data-danger
            onClick={props.onDisable}
          >
            {text.disable}
          </button>
          <Show when={shown() && canWrite()}>
            <button type="button" class="team-confirm" onClick={props.onWrite}>
              {text.write}
            </button>
          </Show>
        </div>
      </Show>
    </div>
  );
}
