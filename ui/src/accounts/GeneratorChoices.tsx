import { For, Show, createSignal, createUniqueId } from "solid-js";
import { ErrorMessage, createAction, createAnswerView } from "../core/parts";
import { createReadAgain } from "../core/read-again";
import type { AccountActions, CoreActions } from "../data/projects-source";
import type { Result } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountProjectionState,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { accountErrorText } from "./errors";
import { handoverSaved } from "./handover-state";

const text = strings.accounts.generator;

export function GeneratorChoices(props: {
  actions: AccountActions;
  core: CoreActions;
  account: Common_Account;
  /** The handover is saved; the account's row says what is not written. */
  onHandedOver: () => void;
}) {
  const action = createAction(props.core);
  const answer = createAnswerView(action.error, action.running);
  const group = createUniqueId();
  const folderId = createUniqueId();
  const [open, setOpen] = createSignal(false);
  const [options, setOptions] = createSignal<Result<"account.generator.get">>();
  const [folder, setFolder] = createSignal("");
  const [choice, setChoice] = createSignal<"keep" | "layer" | "handover">(
    "keep",
  );
  const [preview, setPreview] =
    createSignal<Result<"account.generator.preview">>();
  const [selected, setSelected] = createSignal<number[]>([]);
  const [confirmed, setConfirmed] = createSignal(false);
  const [layerResult, setLayerResult] =
    createSignal<Result<"account.generator.layer">>();
  /** The answer to the handover, with the state that it names. */
  const [saved, setSaved] = createSignal<{
    state?: Common_AccountProjectionState;
  }>();
  const source = () => options()?.layer?.folder;

  function clearReview() {
    setPreview(undefined);
    setSelected([]);
    setConfirmed(false);
  }

  async function load(path?: string, control?: string) {
    answer.pressed(control);
    clearReview();
    setLayerResult(undefined);
    await action.run(async () => {
      setOptions(
        await props.actions.generatorOptions({
          account_id: props.account.id,
          ...(path ? { source: path } : {}),
        }),
      );
    }, "shown");
  }

  const readOptions = createReadAgain(
    props.core,
    () => open() && !options() && !action.running(),
    () => load(),
  );

  async function changeLayer(disable: boolean) {
    const plan = options()?.layer;
    if (!plan) return;
    answer.pressed("layer");
    await action.run(async () => {
      if (!disable && props.account.projection === "none") {
        await props.actions.update({
          account_id: props.account.id,
          projection: "external",
        });
      }
      setLayerResult(
        await props.actions.generatorLayer({
          account_id: props.account.id,
          action: disable ? "disable" : "add",
          source: plan.folder,
          ...(!disable
            ? { destination: plan.destination, content: plan.content }
            : {}),
        }),
      );
      setOptions(
        await props.actions.generatorOptions({
          account_id: props.account.id,
          source: plan.folder,
        }),
      );
    });
  }

  async function checkLayer() {
    const dir = source();
    if (!dir) return;
    answer.pressed("layer");
    await action.run(async () => {
      setLayerResult(
        await props.actions.generatorLayer({
          account_id: props.account.id,
          source: dir,
          action: "check",
        }),
      );
    }, "shown");
  }

  async function readPreview() {
    const dir = source();
    if (!dir) return;
    answer.pressed("preview");
    clearReview();
    await action.run(async () => {
      setPreview(
        await props.actions.generatorPreview({
          account_id: props.account.id,
          source: dir,
        }),
      );
    }, "shown");
  }

  async function commit() {
    const review = preview();
    if (!review || !selected().length || !confirmed()) return;
    answer.pressed("handover");
    if (
      await action.run(async () => {
        const { projection_state } = await props.actions.update({
          account_id: props.account.id,
          projection: "ade",
          confirm_sole_writer: true,
          handover: { review: review.review, targets: selected() },
        });
        setSaved({ state: projection_state });
      })
    ) {
      clearReview();
      props.onHandedOver();
    }
  }

  const refusal = (control?: string) => (
    <Show when={answer.at(control) && action.error()}>
      {(error) => (
        <ErrorMessage
          error={error()}
          texts={accountErrorText}
          place={answer.place}
        />
      )}
    </Show>
  );

  return (
    <div class="accounts-generator">
      <button
        type="button"
        class="quiet"
        aria-expanded={open() ? "true" : "false"}
        onClick={() => {
          const opening = !open();
          setOpen(opening);
          if (opening && !options()) void readOptions();
        }}
      >
        {text.title}
      </button>
      <Show when={open()}>
        <Show when={action.running()}>
          <p class="core-progress" role="status">
            {text.working}
          </p>
        </Show>
        {refusal()}
        <Show when={saved()}>
          {(answered) => (
            <p role="status">
              {/* What waited can be written by now. */}
              {handoverSaved(
                props.account.projection_state ?? answered().state,
              )}
            </p>
          )}
        </Show>
        <Show when={options()}>
          {(found) => (
            <>
              <Show when={found().evidence.length}>
                <ul class="accounts-hints">
                  <For each={found().evidence}>
                    {(line) => <li translate="no">{line}</li>}
                  </For>
                </ul>
              </Show>
              <Show when={props.account.projection !== "ade"}>
                <fieldset class="accounts-choice" disabled={action.running()}>
                  <legend>{text.question}</legend>
                  <For
                    each={
                      found().layer
                        ? (["keep", "layer", "handover"] as const)
                        : (["keep"] as const)
                    }
                  >
                    {(option) => (
                      <label>
                        <input
                          type="radio"
                          name={group}
                          value={option}
                          checked={choice() === option}
                          onChange={() => {
                            setChoice(option);
                            clearReview();
                            action.clear();
                          }}
                        />
                        <span>{text[option]}</span>
                      </label>
                    )}
                  </For>
                </fieldset>
                <Show when={choice() === "keep"}>
                  <p class="muted">{text.keepNote}</p>
                  <Show when={props.account.projection === "none"}>
                    <button
                      type="button"
                      class="quiet"
                      disabled={action.running()}
                      onClick={() => {
                        answer.pressed("keep");
                        void action.run(
                          () =>
                            props.actions.update({
                              account_id: props.account.id,
                              projection: "external",
                            }),
                          "shown",
                        );
                      }}
                    >
                      {text.keep}
                    </button>
                    {refusal("keep")}
                  </Show>
                </Show>
              </Show>
              <Show when={found().sources.length > 1}>
                <label for={folderId}>{text.source}</label>
                <select
                  id={folderId}
                  value={source()}
                  disabled={action.running()}
                  onChange={(event) =>
                    void load(event.currentTarget.value, "source")
                  }
                >
                  <For each={found().sources}>
                    {(item) => <option value={item}>{item}</option>}
                  </For>
                </select>
                {refusal("source")}
              </Show>
              <Show when={!found().layer}>
                <label>
                  {text.otherFolder}
                  <input
                    type="text"
                    value={folder()}
                    spellcheck={false}
                    disabled={action.running()}
                    onInput={(event) => setFolder(event.currentTarget.value)}
                  />
                </label>
                <button
                  type="button"
                  class="quiet"
                  disabled={!folder().trim() || action.running()}
                  onClick={() => void load(folder().trim(), "find")}
                >
                  {text.findSource}
                </button>
                {refusal("find")}
              </Show>
              <Show when={choice() === "layer" && found().layer}>
                {(plan) => (
                  <div class="accounts-note">
                    <p>{text.layerNote}</p>
                    <p>{text.layerAssumes(plan().base, plan().folder)}</p>
                    <p class="path" translate="no">
                      {plan().destination}
                    </p>
                    <pre translate="no">{plan().content}</pre>
                    <Show
                      when={plan().blockers.length > 0 && !found().layer_on}
                    >
                      <p>{text.manual}</p>
                      <ul class="accounts-hints">
                        <For each={Array.from(new Set(plan().blockers))}>
                          {(reason) => <li>{text.blockers[reason]}</li>}
                        </For>
                      </ul>
                    </Show>
                    <p class="muted">{text.remnants}</p>
                    <Show when={layerResult()}>
                      {(result) => (
                        <>
                          <p role="status">{text.layerState[result().state]}</p>
                          <For each={result().items}>
                            {(item) => (
                              <p>
                                <span translate="no">{item.name}</span>
                                {" · "}
                                {text.itemState[item.state]}
                                <span class="path" translate="no">
                                  {item.path}
                                </span>
                              </p>
                            )}
                          </For>
                          <For each={result().paths}>
                            {(path) => (
                              <p class="path" translate="no">
                                {path}
                              </p>
                            )}
                          </For>
                        </>
                      )}
                    </Show>
                    <button
                      type="button"
                      class="primary"
                      disabled={action.running()}
                      onClick={() => void changeLayer(found().layer_on)}
                    >
                      {found().layer_on
                        ? text.disable
                        : plan().blockers.length
                          ? text.prepare
                          : text.layer}
                    </button>
                    <Show when={found().layer_on}>
                      <button
                        type="button"
                        class="quiet"
                        disabled={action.running()}
                        onClick={() => void checkLayer()}
                      >
                        {text.checkLayer}
                      </button>
                    </Show>
                    {refusal("layer")}
                  </div>
                )}
              </Show>
              <Show
                when={
                  choice() === "handover" &&
                  props.account.projection !== "ade" &&
                  found().layer
                }
              >
                <div class="accounts-note">
                  <p>{text.handoverNote}</p>
                  <button
                    type="button"
                    class="quiet"
                    disabled={action.running()}
                    onClick={() => void readPreview()}
                  >
                    {text.preview}
                  </button>
                  {refusal("preview")}
                  <Show when={preview()}>
                    {(review) => (
                      <>
                        <Show when={review().targets.length === 0}>
                          <p>{text.noTargets}</p>
                        </Show>
                        <For each={review().targets}>
                          {(target) => (
                            <label class="accounts-check accounts-generator-target">
                              <input
                                type="checkbox"
                                disabled={target.blocked || action.running()}
                                checked={selected().includes(target.id)}
                                onChange={(event) => {
                                  const checked = event.currentTarget.checked;
                                  setSelected((previous) =>
                                    checked
                                      ? [...previous, target.id]
                                      : previous.filter(
                                          (id) => id !== target.id,
                                        ),
                                  );
                                  setConfirmed(false);
                                }}
                              />
                              <span>
                                <span class="path" translate="no">
                                  {target.path}
                                  {target.key
                                    ? ` [${target.key.join(".")}]`
                                    : ""}
                                </span>
                                <span class="muted">
                                  {text.scope[target.scope]} ·{" "}
                                  {text.kind[target.kind]}
                                  {target.size === null
                                    ? ""
                                    : ` · ${text.bytes(target.size)}`}
                                </span>
                                <span>
                                  {target.blocked
                                    ? text.blocked
                                    : target.current_hash ===
                                        target.generated_hash
                                      ? text.same
                                      : text.differs}
                                </span>
                              </span>
                            </label>
                          )}
                        </For>
                        <Show when={review().left_out.length > 0}>
                          <p>{text.leftOut}</p>
                          <ul class="accounts-hints">
                            <For each={review().left_out}>
                              {(item) => <li translate="no">{item}</li>}
                            </For>
                          </ul>
                        </Show>
                        <Show when={selected().length > 0}>
                          <p>{text.stopFirst}</p>
                          <label class="accounts-check">
                            <input
                              type="checkbox"
                              checked={confirmed()}
                              disabled={action.running()}
                              onChange={(event) =>
                                setConfirmed(event.currentTarget.checked)
                              }
                            />
                            <span>{text.confirm}</span>
                          </label>
                          <button
                            type="button"
                            class="primary"
                            disabled={!confirmed() || action.running()}
                            onClick={() => void commit()}
                          >
                            {text.handover}
                          </button>
                          {refusal("handover")}
                        </Show>
                      </>
                    )}
                  </Show>
                </div>
              </Show>
            </>
          )}
        </Show>
      </Show>
    </div>
  );
}
