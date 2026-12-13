import { For, Show, createMemo, createSignal, onSettled } from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import type {
  Common_TaskKind,
  Common_UsageOutcomesAvailable,
  Common_UsageTaskMeasures,
} from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { More, firstRows, focusRow } from "./parts";
import type { ModelRow } from "./usage-source";
import "./model-outcomes.css";

const text = strings.usage.modelOutcomes;

export function OutcomeCounts(props: { measures: Common_UsageTaskMeasures }) {
  const entries = () =>
    [
      [text.closed, props.measures.closed],
      [text.reviewed, props.measures.known_first_review],
      [text.passed, props.measures.passed_first_review],
      [text.sentBack, props.measures.sent_back],
      [text.reopened, props.measures.reopened],
      [text.regressions, props.measures.regressions],
      [text.tokens, props.measures.counted_tokens_per_task],
    ] as const;

  return (
    <dl class="model-outcome-counts">
      <For each={entries()}>
        {([label, count]) => (
          <div>
            <dt class="muted">{label}</dt>
            <dd>{count === null ? text.noUsage : strings.number(count)}</dd>
          </div>
        )}
      </For>
    </dl>
  );
}

function share(sample: Common_UsageTaskMeasures): number {
  return sample.passed_first_review / sample.known_first_review;
}

export function ModelOutcomes(props: {
  outcomes: Common_UsageOutcomesAvailable;
  models: readonly ModelRow[];
}) {
  const [choice, setChoice] = createSignal<Common_TaskKind>();
  const [all, setAll] = createSignal(false);
  let list: HTMLUListElement | undefined;
  const options = createMemo(() =>
    Array.from(
      new Set(
        props.models.flatMap(
          (model) => model.task_kinds?.map((item) => item.kind) ?? [],
        ),
      ),
      (kind) => ({ value: kind, label: text.kinds[kind] }),
    ),
  );
  const kind = () =>
    options().find((option) => option.value === choice())?.value ??
    options()[0]?.value;
  const rows = createMemo(() =>
    props.models
      .flatMap((model) => {
        const sample = model.task_kinds?.find((item) => item.kind === kind());
        return sample ? [{ model, sample }] : [];
      })
      .sort((a, b) => {
        if (a.sample.rating !== "shown")
          return b.sample.rating === "shown" ? 1 : 0;
        if (b.sample.rating !== "shown") return -1;
        return share(b.sample) - share(a.sample);
      }),
  );
  const shown = () => (all() ? rows() : rows().slice(0, firstRows));
  const hidden = () => rows().length - shown().length;

  return (
    <section class="model-outcomes" aria-label={text.title}>
      <div class="model-outcomes-head">
        <h2>{text.title}</h2>
        <Show when={kind()}>
          {(value) => (
            <Dropdown
              label={text.kind}
              value={value()}
              options={options()}
              onChange={(next) => {
                setChoice(next);
                setAll(false);
              }}
            />
          )}
        </Show>
      </div>
      <p class="muted model-outcomes-summary">
        {(
          [
            [text.closed, props.outcomes.closed],
            [text.mixed, props.outcomes.mixed],
            [text.unattributed, props.outcomes.unattributed],
          ] as const
        )
          .map(([label, count]) => `${label} ${strings.number(count)}`)
          .join(" · ")}
      </p>
      <Show when={kind()} fallback={<p class="muted">{text.empty}</p>}>
        <p class="usage-note muted">
          {text.minimum(
            props.outcomes.min_tasks,
            strings.percentOf(props.outcomes.min_coverage_percent),
          )}
        </p>
        <ul ref={(element) => (list = element)} class="model-outcome-rows">
          <For each={shown()}>
            {({ model, sample }) => (
              <li
                class="model-outcome-row"
                data-rating={sample.rating}
                data-usage-row
                tabindex="-1"
              >
                <div class="model-outcome-model">
                  <ClientMark client={model.client} />
                  <span translate="no">{model.model}</span>
                  <strong>
                    {sample.rating === "shown"
                      ? strings.percentOf(share(sample) * 100)
                      : text.rating[sample.rating]}
                  </strong>
                </div>
                <OutcomeCounts measures={sample} />
              </li>
            )}
          </For>
        </ul>
        <Show when={hidden() > 0}>
          <More
            name="model-outcomes"
            label={strings.usage.models.more(hidden())}
            onOpen={() => {
              setAll(true);
              onSettled(() => focusRow(list, firstRows));
            }}
          />
        </Show>
      </Show>
    </section>
  );
}
