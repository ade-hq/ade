import {
  For,
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  flush,
} from "solid-js";
import { ErrorMessage, createAction, createAnswerView } from "../core/parts";
import { createReadAgain } from "../core/read-again";
import type { AccountActions, CoreActions } from "../data/projects-source";
import type { Result } from "../ipc/wire";
import type { Common_Account } from "../ipc/wire.generated";
import { strings } from "../strings";
import { accountErrorText } from "./errors";
import { signLines } from "./generator-signs";
import { createHandoverLine, handoverTrouble } from "./handover-state";

const text = strings.accounts.generator;

export function GeneratorChoices(props: {
  actions: AccountActions;
  core: CoreActions;
  account: Common_Account;
  /** Goes up at each press of the row's button for a new review. */
  reviews: number;
  /** The handover is saved; the account's row says what is not written. */
  onHandedOver: () => void;
}) {
  const program = () => strings.accounts.clients[props.account.client];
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
  const saved = createHandoverLine(() => props.account.projection_state);
  const source = () => options()?.layer?.folder;
  // Handed over once already, and their Rulesync changed before the first write.
  const again = () => handoverTrouble(props.account)?.fix === "review";
  let block: HTMLDivElement | undefined;
  let files: HTMLDivElement | undefined;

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
      const review = await props.actions.generatorPreview({
        account_id: props.account.id,
        source: dir,
      });
      setPreview(review);
      // Only a new review has them: what was handed over before. The rest and
      // the confirmation are the person's to tick.
      setSelected(
        review.targets
          .filter((target) => target.chosen && !target.blocked)
          .map((target) => target.id),
      );
    }, "shown");
  }

  /** Straight to the files, from the source that was handed over. */
  async function reviewAgain() {
    // A second press while the first one still reads.
    if (action.running()) return;
    setOpen(true);
    block?.focus();
    await readOptions();
    flush();
    if (action.error()) return;
    await readPreview();
    flush();
    files?.scrollIntoView({ block: "nearest" });
  }
  createEffect(
    () => props.reviews,
    (presses) => {
      if (presses) void reviewAgain();
    },
  );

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
        saved.answered(projection_state);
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
    <div
      class="accounts-generator"
      tabindex={-1}
      ref={(element) => (block = element)}
    >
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
        <Show when={saved.line()}>
          {(line) => <p role="status">{line()}</p>}
        </Show>
        <Show when={options()}>
          {(found) => (
            <>
              {/* Why another tool counted as the writer: past once it is handed over. */}
              <Show when={!saved.line() && found().evidence.length}>
                <ul class="accounts-hints accounts-sentences">
                  <For each={signLines(found(), program())}>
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
                      <ul class="accounts-hints accounts-sentences">
                        <For each={Array.from(new Set(plan().blockers))}>
                          {(reason) => <li>{text.blockers[reason]}</li>}
                        </For>
                      </ul>
                    </Show>
                    <p class="muted">{text.remnants}</p>
                    <Show when={layerResult()}>
                      {(result) => (
                        <>
                          <p role="status">
                            {text.layerState[result().state]}
                            <Show when={result().node_download_failed}>
                              <br />
                              {text.layerNodeDownloadFailed}
                            </Show>
                          </p>
                          <For each={result().items}>
                            {(item) => (
                              <p>
                                <span translate="no">{item.name}</span>
                                {" · "}
                                {item.state === "remnant"
                                  ? text.itemState.remnant(program())
                                  : text.itemState[item.state]}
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
                  (props.account.projection === "ade"
                    ? again()
                    : choice() === "handover") && found().layer
                }
              >
                <div class="accounts-note" ref={(element) => (files = element)}>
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
                                  {(() => {
                                    const scope = text.scope[target.scope];
                                    return typeof scope === "function"
                                      ? scope(program())
                                      : scope;
                                  })()}{" "}
                                  · {text.kind[target.kind]}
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
