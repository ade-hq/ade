import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import type {
  Common_TaskKind,
  Common_UsageOutcomesAvailable,
  Common_UsageTaskMeasures,
} from "../ipc/wire.generated";
import { Dropdown } from "../shell/Dropdown";
import { strings } from "../strings";
import { Brief, More, firstRows, focusRow } from "./parts";
import { clientName, modelLabel, modelLabelTitle } from "./texts";
import type { ModelRow } from "./usage-source";
import "./model-outcomes.css";

const text = strings.usage.modelOutcomes;
const columns = [
  [text.closed, "closed"],
  [text.reviewed, "known_first_review"],
  [text.passed, "passed_first_review"],
  [text.sentBack, "sent_back"],
  [text.reopened, "reopened"],
  [text.regressions, "regressions"],
  [text.tokens, "counted_tokens_per_task"],
] as const;

function CountHeadings() {
  return (
    <For each={columns}>
      {([label]) => (
        <th role="columnheader" scope="col" class="usage-number">
          {label}
        </th>
      )}
    </For>
  );
}

function CountCells(props: { measures: Common_UsageTaskMeasures }) {
  return (
    <For each={columns}>
      {([label, field]) => {
        const count = () => {
          const value = props.measures[field];
          if (value === null) return text.noUsage;
          const full = strings.number(value);
          return field === "counted_tokens_per_task" ? (
            <Brief short={strings.usage.spend.amount(value)} full={full} />
          ) : (
            <span class="model-outcome-number">{full}</span>
          );
        };
        return (
          <td role="cell" class="usage-number">
            <span class="model-outcome-mobile muted" aria-hidden="true">
              {label}
            </span>
            {count()}
          </td>
        );
      }}
    </For>
  );
}

export function OutcomeCounts(props: { measures: Common_UsageTaskMeasures }) {
  return (
    <table
      class="usage-table model-outcome-table"
      role="table"
      aria-label={text.detailTitle}
    >
      <thead role="rowgroup">
        <tr role="row">
          <CountHeadings />
        </tr>
      </thead>
      <tbody role="rowgroup">
        <tr role="row">
          <CountCells measures={props.measures} />
        </tr>
      </tbody>
    </table>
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
  const filterId = createUniqueId();
  const filterHintId = createUniqueId();
  let table: HTMLTableElement | undefined;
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
  const minimum = () =>
    text.minimum(
      props.outcomes.min_tasks,
      strings.percentOf(props.outcomes.min_coverage_percent),
    );

  return (
    <section class="model-outcomes" aria-label={text.title}>
      <div class="model-outcomes-head">
        <h2>{text.title}</h2>
        <Show when={kind()}>
          {(value) => (
            <div class="model-outcome-filter" title={text.kindHint}>
              <label for={filterId}>{text.kind}</label>
              <span class="visually-hidden" id={filterHintId}>
                {text.kindHint}
              </span>
              <Dropdown
                id={filterId}
                label={text.kind}
                describedBy={filterHintId}
                value={value()}
                options={options()}
                onChange={(next) => {
                  setChoice(next);
                  setAll(false);
                }}
              />
            </div>
          )}
        </Show>
      </div>
      <details class="muted model-outcomes-summary">
        <summary>
          {text.closed} {strings.number(props.outcomes.closed)}
          {" · "}
          {text.mixed} {strings.number(props.outcomes.mixed)}
          {" · "}
          {text.unattributed} {strings.number(props.outcomes.unattributed)}
        </summary>
        <p class="usage-note">{text.mixedHint}</p>
        <p class="usage-note">{text.unattributedHint}</p>
      </details>
      <Show when={kind()} fallback={<p class="muted">{text.empty}</p>}>
        <p class="model-outcome-mobile usage-note muted">
          {text.scoreMeaning}. {minimum()}
        </p>
        <table
          ref={(element) => (table = element)}
          class="usage-table model-outcome-table model-rating-table"
          role="table"
          aria-label={text.title}
        >
          <thead role="rowgroup">
            <tr role="row">
              <th
                role="columnheader"
                scope="col"
                class="model-outcome-name-column"
              >
                {strings.usage.models.columns.model}
              </th>
              <CountHeadings />
              <th
                role="columnheader"
                scope="col"
                class="model-outcome-rating-column"
              >
                {text.score}
                <span class="model-outcome-score-meaning">
                  {text.scoreMeaning}
                </span>
                <span class="model-outcome-minimum">{minimum()}</span>
              </th>
            </tr>
          </thead>
          <tbody role="rowgroup">
            <For each={shown()}>
              {({ model, sample }) => (
                <tr
                  role="row"
                  data-rating={sample.rating}
                  data-usage-row
                  tabindex="-1"
                >
                  <th
                    role="rowheader"
                    scope="row"
                    class="model-outcome-name-cell"
                  >
                    <div class="model-outcome-model">
                      <ClientMark client={model.client} />
                      <span
                        class="usage-name"
                        translate={model.model === null ? undefined : "no"}
                        title={modelLabelTitle(model)}
                      >
                        {modelLabel(model)}
                      </span>
                      <span class="visually-hidden">
                        {clientName(model.client)}
                      </span>
                    </div>
                  </th>
                  <CountCells measures={sample} />
                  <td role="cell" class="model-outcome-rating-cell">
                    <span class="model-outcome-mobile muted" aria-hidden="true">
                      {text.score}
                    </span>
                    <strong class="model-outcome-score">
                      {sample.rating === "shown"
                        ? strings.percentOf(share(sample) * 100)
                        : text.rating[sample.rating]}
                    </strong>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
        <Show when={hidden() > 0}>
          <More
            name="model-outcomes"
            label={strings.usage.models.more(hidden())}
            onOpen={() => {
              setAll(true);
              onSettled(() => focusRow(table, firstRows));
            }}
          />
        </Show>
      </Show>
    </section>
  );
}
