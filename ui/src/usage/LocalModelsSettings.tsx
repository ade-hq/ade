// «Настройки» → «Локальные модели» (local-engines.md 11.4, ADE-26): how many
// GB of card memory a model start keeps free, on a card with a screen and on
// one without. Only the person at the computer changes them; a paired phone
// reads them on the Local models page.
import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
} from "solid-js";
import { CoreNotReady } from "../data/core-source";
import { CoreError } from "../ipc/client";
import type { CoreActions } from "../data/projects-source";
import { createAction, createAnswerView, ErrorMessage } from "../core/parts";
import { settingText } from "../core/settings-registry";
import { strings } from "../strings";

const text = strings.localModels.engines;

/** The two settings of local-engines.md 11.4, in the order they show. */
export const keptFreeSettings = [
  "gpu_kept_free_with_screen_gib",
  "gpu_kept_free_without_screen_gib",
] as const;
type KeptFreeSetting = (typeof keptFreeSettings)[number];

/** The registry's bounds of both settings, in whole GB. */
const mostGib = 64;

export function LocalModelsSettings(props: { core: CoreActions }) {
  const action = createAction(props.core);
  const answer = createAnswerView(action.error, action.running);
  const [values, setValues] = createSignal<
    Partial<Record<KeptFreeSetting, number>>
  >({});
  const [unreadable, setUnreadable] = createSignal(false);
  createEffect(
    () => props.core.terminalClient(),
    (client) => {
      if (!client) return;
      let active = true;
      void Promise.all(
        keptFreeSettings.map((id) => client.request("settings.get", { id })),
      ).then(
        (answers) => {
          if (!active) return;
          const next: Partial<Record<KeptFreeSetting, number>> = {};
          keptFreeSettings.forEach((id, index) => {
            const value = answers[index]?.value;
            if (typeof value === "number") next[id] = value;
          });
          setUnreadable(false);
          setValues(next);
        },
        (cause: unknown) => {
          if (!active) return;
          // An older core has no such settings: the section then shows nothing.
          setUnreadable(preferencesUnreadable(cause));
        },
      );
      return () => {
        active = false;
      };
    },
  );
  const owner = () =>
    props.core.terminalClient()?.welcome.principal.kind === "owner";
  const live = () => props.core.connection().state === "live";
  const change = (id: KeptFreeSetting, value: number) => {
    answer.pressed(id);
    void action.run(async () => {
      const client = props.core.terminalClient();
      if (!client) throw new CoreNotReady("disconnected");
      await client.request("settings.set", { id, value });
      setValues((before) => ({ ...before, [id]: value }));
    }, "shown");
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

/** The preferences file cannot be read, so launches take the defaults
 * (local-engines.md 11.4). */
function preferencesUnreadable(cause: unknown): boolean {
  return (
    cause instanceof CoreError &&
    cause.code === "unavailable" &&
    cause.payload.details.dependency === "preferences"
  );
}
