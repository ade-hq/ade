// «Модели (рейтинг)»: models ranked by the tasks they closed, as a row naming
// the first three. No source counts them yet, so the demo says «нет данных».
import { For, Show, createSignal } from "solid-js";
import { SparkIcon } from "../shell/icons";
import { strings } from "../strings";
import type { ModelRank } from "./overview-source";
import { NoData, RowBlock, noValue } from "./parts";

const text = strings.overview.models;

/** Places the card shows. */
const modelsShown = 3;

export function ModelsCard(props: { models: readonly ModelRank[] | null }) {
  const [expanded, setExpanded] = createSignal(false);
  const summary = () =>
    props.models && props.models.length > 0
      ? props.models
          .slice(0, modelsShown)
          .map((model) => model.model)
          .join(" · ")
      : noValue;
  return (
    <RowBlock
      area="models"
      icon={<SparkIcon />}
      title={text.title}
      qualifier={text.qualifier}
      summary={summary()}
      literal
      expanded={expanded()}
      onToggle={() => setExpanded((open) => !open)}
    >
      <Show
        when={props.models && props.models.length > 0 ? props.models : null}
        keyed
        fallback={<NoData text={text.noDataText} />}
      >
        {(models) => (
          <ol class="ov-model-list">
            <For each={models.slice(0, modelsShown)}>
              {(model, index) => (
                <li class="ov-model">
                  <span class="ov-model-rank" aria-hidden="true">
                    {strings.number(index() + 1)}
                  </span>
                  <span
                    class="ov-model-name"
                    translate="no"
                    title={model.model}
                  >
                    {model.model}
                  </span>
                  <span class="ov-model-closed muted">
                    {text.closed(model.closed)}
                  </span>
                </li>
              )}
            </For>
          </ol>
        )}
      </Show>
    </RowBlock>
  );
}
