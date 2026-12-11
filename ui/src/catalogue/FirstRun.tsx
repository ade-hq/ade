// The first-run screen (homes.md S11-f): what 1.3 found, his own memory
// server, which stays as it is, the choice of option A or B for the layer and
// for memory, then the onboarding questions one at a time with «Добавить» and
// «Пропустить». Nothing is turned on before an answer; a skipped question
// adds nothing.
import { For, Show, createSignal, createUniqueId } from "solid-js";
import { strings } from "../strings";
import type { CatalogueSource } from "./demo";
import type { OpenLayer } from "./LayerDialog";
import {
  addition,
  bundleItems,
  ownerMemoryOffered,
  setupChoicesMissing,
  type LayerMode,
  type MemoryMode,
  type Question,
} from "./model";
import { FoundRows, Group } from "./parts";

const text = strings.catalogue.setup;

function Options<T extends string>(props: {
  legend: string;
  name: string;
  value: T | null;
  options: readonly {
    value: T;
    title: string;
    text: string;
    disabled?: boolean;
  }[];
  onChange: (value: T) => void;
}) {
  return (
    <fieldset class="choices catalogue-choices" data-setup={props.name}>
      <legend>{props.legend}</legend>
      <For each={props.options}>
        {(option) => (
          <label class="choice">
            <input
              type="radio"
              name={props.name}
              value={option.value}
              checked={props.value === option.value}
              disabled={option.disabled}
              onChange={() => props.onChange(option.value)}
            />
            <span class="choice-text">
              <span>{option.title}</span>
              <span class="muted">{option.text}</span>
            </span>
          </label>
        )}
      </For>
    </fieldset>
  );
}

function QuestionStep(props: {
  source: CatalogueSource;
  question: Question;
  index: number;
  total: number;
  onBack: () => void;
  onNext: () => void;
}) {
  const titleId = createUniqueId();
  const words = () => text.questions[props.question.id];
  const single = () => props.question.options.length === 1;
  const [picked, setPicked] = createSignal<readonly string[]>([]);
  const toggle = (id: string, on: boolean) =>
    setPicked((current) =>
      on ? [...current, id] : current.filter((value) => value !== id),
    );
  /** What an option adds: its recommendations with their item counts, servers, memory. */
  const adds = (optionId: string) => {
    const state = props.source.state;
    const add = addition(props.question, [optionId]);
    const names = [
      ...add.bundles.map((bundle) =>
        text.bundle(
          strings.catalogue.bundles[bundle] ?? bundle,
          bundleItems(state, bundle).length,
        ),
      ),
      ...add.servers,
      ...(add.memory ? [text.memoryAdds] : []),
    ];
    return text.adds(names.join(", "));
  };
  return (
    <section
      class="catalogue-question"
      aria-labelledby={titleId}
      data-question={props.question.id}
    >
      <p class="muted catalogue-progress">
        {text.progress(props.index + 1, props.total)}
      </p>
      <h4 id={titleId}>{words()?.title}</h4>
      <p class="muted">{words()?.hint}</p>
      <Show
        when={!single()}
        fallback={<p class="muted">{adds(props.question.options[0]!.id)}</p>}
      >
        <div class="choices">
          <For each={props.question.options}>
            {(option) => (
              <label class="choice">
                <input
                  type="checkbox"
                  checked={picked().includes(option.id)}
                  onChange={(event) =>
                    toggle(option.id, event.currentTarget.checked)
                  }
                />
                <span class="choice-text">
                  <span>{words()?.options[option.id] ?? option.id}</span>
                  <span class="muted">{adds(option.id)}</span>
                </span>
              </label>
            )}
          </For>
        </div>
      </Show>
      <div class="catalogue-actions">
        <button type="button" class="quiet" onClick={props.onBack}>
          {text.back}
        </button>
        <button
          type="button"
          data-skip
          onClick={() => {
            props.source.actions.skip(props.question.id);
            props.onNext();
          }}
        >
          {text.skip}
        </button>
        <button
          type="button"
          class="primary"
          data-add
          disabled={!single() && picked().length === 0}
          onClick={() => {
            props.source.actions.answer(
              props.question.id,
              single() ? [props.question.options[0]!.id] : picked(),
            );
            props.onNext();
          }}
        >
          {single()
            ? (words()?.options[props.question.options[0]!.id] ?? text.add)
            : text.add}
        </button>
      </div>
    </section>
  );
}

export function FirstRun(props: {
  source: CatalogueSource;
  openLayer: OpenLayer;
  onDone: () => void;
}) {
  const state = () => props.source.state;
  const actions = () => props.source.actions;
  /** -1: the choices; 0 and up: the question with that index. */
  const [step, setStep] = createSignal(-1);
  const questions = () => state().questions;
  const next = () => {
    if (step() + 1 < questions().length) setStep(step() + 1);
    else {
      actions().finishSetup();
      props.onDone();
    }
  };
  /** The layer dialog asks for consent before the layer goes on, and turns it off. */
  const afterChoices = () => {
    const layer = state().layer;
    const mode = state().setup.layer;
    const asks =
      layer !== null &&
      ((mode === "layer" && layer.state === "off") ||
        (mode === "keep" && layer.state !== "off"));
    if (asks) props.openLayer(() => setStep(0));
    else setStep(0);
  };

  const layerOptions: () => {
    value: LayerMode;
    title: string;
    text: string;
  }[] = () => [
    { value: "layer", ...text.layer.layer },
    { value: "keep", ...text.layer.keep },
  ];
  const memoryOptions: () => {
    value: MemoryMode;
    title: string;
    text: string;
    disabled: boolean;
  }[] = () => [
    {
      value: "owner",
      title: text.memory.owner.title,
      text: !state().found.memory
        ? strings.catalogue.found.noMemory
        : ownerMemoryOffered(state().found)
          ? text.memory.owner.text
          : text.closed,
      disabled: !ownerMemoryOffered(state().found),
    },
    { value: "bundled", ...text.memory.bundled, disabled: false },
  ];
  return (
    <div class="catalogue-first-run" data-first-run>
      <Show
        when={step() >= 0 && questions()[step()]}
        keyed
        fallback={
          <>
            <p class="catalogue-lead">{text.intro}</p>
            <Group title={strings.catalogue.found.title}>
              <FoundRows state={state()} />
            </Group>
            <Show when={state().found.rulesync}>
              <Options
                legend={text.layerTitle}
                name="layer"
                value={state().setup.layer}
                options={layerOptions()}
                onChange={(mode) => actions().chooseLayer(mode)}
              />
            </Show>
            <Options
              legend={text.memoryTitle}
              name="memory"
              value={state().setup.memory}
              options={memoryOptions()}
              onChange={(mode) => actions().chooseMemory(mode)}
            />
            <div class="catalogue-actions">
              <button
                type="button"
                class="primary"
                data-next
                disabled={setupChoicesMissing(state())}
                onClick={afterChoices}
              >
                {text.next}
              </button>
            </div>
          </>
        }
      >
        {(question) => (
          <QuestionStep
            source={props.source}
            question={question}
            index={step()}
            total={questions().length}
            onBack={() => setStep(step() - 1)}
            onNext={next}
          />
        )}
      </Show>
    </div>
  );
}
