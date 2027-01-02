// «Настройки» → «Локальные модели» (local-engines.md 11.4, ADE-26): how many
// GB of card memory a model start keeps free, on a card with a screen and on
// one without. Only the person at the computer changes them; a paired phone
// reads them on the Local models page.
import { For, Show, createUniqueId } from "solid-js";
import type { CoreActions } from "../data/projects-source";
import { createAction, createAnswerView, ErrorMessage } from "../core/parts";
import { settingText } from "../core/settings-registry";
import { strings } from "../strings";
import {
  createKeptFreeValues,
  keptFreeSettings,
  type KeptFreeSetting,
} from "./kept-free-values";

const text = strings.localModels.engines;

/** The registry's bounds of both settings, in whole GB. */
const mostGib = 64;

export function LocalModelsSettings(props: { core: CoreActions }) {
  const action = createAction(props.core);
  const answer = createAnswerView(action.error, action.running);
  const { values, unreadable, save } = createKeptFreeValues(props.core);
  const owner = () =>
    props.core.terminalClient()?.welcome.principal.kind === "owner";
  const live = () => props.core.connection().state === "live";
  const change = (id: KeptFreeSetting, value: number) => {
    answer.pressed(id);
    void action.run(() => save(id, value), "shown");
  };
  return (
    <div class="settings-group local-models-settings">
      <Show when={unreadable()}>
        <p class="settings-row muted" role="status">
          {text.keptFreeUnreadable}
        </p>
      </Show>
      <For each={keptFreeSettings}>
        {(id) => {
          const fieldId = createUniqueId();
          const hintId = createUniqueId();
          const value = () => values()[id];
          return (
            <Show when={value() !== undefined}>
              <>
                <form
                  class="settings-row settings-field"
                  onSubmit={(event) => {
                    event.preventDefault();
                    const field = event.currentTarget.elements.namedItem("gib");
                    if (!(field instanceof HTMLInputElement)) return;
                    const gib = field.valueAsNumber;
                    if (Number.isInteger(gib) && gib >= 0 && gib <= mostGib)
                      change(id, gib);
                  }}
                >
                  <span class="settings-row-text">
                    <label for={fieldId}>{settingText(id, "label")}</label>
                    <span id={hintId} class="muted">
                      {settingText(id, "description")}{" "}
                      {settingText(id, "effect")}
                    </span>
                  </span>
                  <Show
                    when={owner()}
                    fallback={
                      <output>{text.keptFreeValue(String(value()))}</output>
                    }
                  >
                    <span class="settings-field-control">
                      <input
                        id={fieldId}
                        name="gib"
                        type="number"
                        inputmode="numeric"
                        min={0}
                        max={mostGib}
                        step={1}
                        required
                        autocomplete="off"
                        aria-describedby={hintId}
                        value={value()}
                      />
                      <button
                        type="submit"
                        class="ov-button"
                        disabled={action.running() || !live()}
                      >
                        {text.keptFreeSave}
                      </button>
                    </span>
                  </Show>
                </form>
                <Show when={answer.at(id) && action.error()}>
                  {(error) => (
                    <ErrorMessage error={error()} plain place={answer.place} />
                  )}
                </Show>
              </>
            </Show>
          );
        }}
      </For>
    </div>
  );
}
