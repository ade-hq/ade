// «Модели»: the project's most used models over seven days, as a row naming
// the first three; opened, their sessions and tokens (usage.md 6.4).
import { For, Show, createSignal, useContext } from "solid-js";
import { modelIdAttributes, modelName } from "../clients/model-name";
import { ChevronRight, SparkIcon } from "../shell/icons";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { usageHref } from "../usage/address";
import { UsageSourceContext } from "../usage/usage-source";
import { ListPreview, NoData, RowBlock, noValue } from "./parts";

const text = strings.overview.models;
const usage = strings.usage;

/** Models the card names. */
const modelsShown = 3;

export function ModelsCard(props: { projectId: string; open: boolean }) {
  const source = useContext(UsageSourceContext);
  const [expanded, setExpanded] = createSignal(false);
  const watch = source.watchModels(() =>
    props.open
      ? { period: "7d", filter: { project_id: props.projectId } }
      : null,
  );
  const models = () => (watch.problem() ? [] : (watch.result()?.models ?? []));
  const name = (model: { model: string | null }) =>
    model.model === null ? usage.models.unknown : modelName(model.model);
  const namesShown = () => models().slice(0, modelsShown);
  const modelIds = () =>
    namesShown()
      .flatMap(({ model }) => model ?? [])
      .join(" · ") || undefined;
  const summary = () =>
    models().length > 0 ? namesShown().map(name).join(" · ") : noValue;
  const without = () => {
    const problem = watch.problem();
    if (problem) return usage.problems[problem];
    return watch.result() ? usage.spend.emptyText : usage.loading;
  };
  const href = () =>
    usageHref("resources", { part: "models", scope: props.projectId });
  return (
    <RowBlock
      area="models"
      icon={<SparkIcon />}
      title={text.title}
      summary={summary()}
      summaryDescription={modelIds()}
      literal
      expanded={expanded()}
      onToggle={() => setExpanded((open) => !open)}
      end={
        <a
          class="ov-link"
          href={href()}
          onClick={(event) => followInApp(event, href())}
        >
          {usage.card.allModels}
          <ChevronRight />
        </a>
      }
    >
      <Show when={models().length > 0} fallback={<NoData text={without()} />}>
        <ListPreview count={models().length} initial={modelsShown}>
          {(limit, id) => (
            <ul class="ov-model-list" id={id}>
              <For each={models().slice(0, limit())}>
                {(model) => (
                  <li class="ov-model">
                    <span
                      class="ov-model-name"
                      translate={model.model === null ? undefined : "no"}
                      {...modelIdAttributes(model.model)}
                    >
                      {name(model)}
                    </span>
                    <span class="ov-model-count muted">
                      {usage.spend.sessions(model.sessions)}
                      {" · "}
                      {strings.overview.spend.tokens(model.counted_tokens)}
                    </span>
                  </li>
                )}
              </For>
            </ul>
          )}
        </ListPreview>
        <Show when={watch.result()?.outcomes.state === "unavailable"}>
          <p class="muted ov-model-note">{usage.models.noRating}</p>
        </Show>
      </Show>
    </RowBlock>
  );
}
