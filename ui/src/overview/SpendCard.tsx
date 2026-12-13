// «Расход»: the project's tokens over seven days and what they would cost at
// API prices, as a row; opened, the token kinds and the top three models
// (docs/contracts/usage.md 6.4).
import { For, Show, createSignal, createUniqueId, useContext } from "solid-js";
import { ChevronRight, DatabaseIcon } from "../shell/icons";
import { followInApp } from "../shell/section-list";
import { modelIdAttributes } from "../clients/model-name";
import { strings } from "../strings";
import { usageHref } from "../usage/address";
import { TokenKinds } from "../usage/parts";
import { keyLabel, keyModelId, priceShort, priceText } from "../usage/texts";
import { UsageSourceContext } from "../usage/usage-source";
import { NoData, RowBlock, ShowAll, noValue } from "./parts";

const text = strings.overview.spend;
const usage = strings.usage;

/** Models the open row names. */
const modelsShown = 3;
/** The maximum breakdown size supported by the core. */
const allModels = 1_000;

export function SpendCard(props: { projectId: string; open: boolean }) {
  const source = useContext(UsageSourceContext);
  const [expanded, setExpanded] = createSignal(false);
  const [all, setAll] = createSignal(false);
  const listId = createUniqueId();
  const watch = source.watchSpend(() =>
    props.open
      ? {
          period: "7d",
          by: "model",
          filter: { project_id: props.projectId },
          limit: expanded() && all() ? allModels : modelsShown,
        }
      : null,
  );
  const spent = () => {
    const result = watch.problem() && !all() ? undefined : watch.result();
    return result && result.total.sessions + result.total.counted_tokens > 0
      ? result
      : undefined;
  };
  const models = () =>
    spent()?.rows.filter((row) => row.key.kind === "model") ?? [];
  const rest = () => spent()?.rows.find((row) => row.key.kind === "rest")?.key;
  const hidden = () => {
    const key = rest();
    return key?.kind === "rest" ? key.rows : 0;
  };
  const summary = (price: typeof priceText) => {
    const total = spent()?.total;
    return total
      ? usage.card.spend(
          usage.periods["7d"],
          text.tokens(total.counted_tokens),
          price(total),
        )
      : noValue;
  };
  const without = () => {
    const problem = watch.problem();
    if (problem) return usage.problems[problem];
    return watch.result() ? usage.spend.emptyText : usage.loading;
  };
  const href = () =>
    usageHref("resources", { part: "spend", scope: props.projectId });
  return (
    <RowBlock
      area="spend"
      icon={<DatabaseIcon />}
      title={text.title}
      summary={summary(priceText)}
      brief={summary(priceShort)}
      expanded={expanded()}
      onToggle={() => setExpanded((open) => !open)}
      end={
        <a
          class="ov-link"
          href={href()}
          onClick={(event) => followInApp(event, href())}
        >
          {usage.card.allSpend}
          <ChevronRight />
        </a>
      }
    >
      <Show when={spent()} fallback={<NoData text={without()} />}>
        {(result) => (
          <div class="ov-spend-body">
            <TokenKinds tokens={result().total.tokens} />
            <ul class="ov-model-list" id={listId}>
              <For each={models().slice(0, all() ? allModels : modelsShown)}>
                {(row) => (
                  <li class="ov-model">
                    <span
                      class="ov-model-name"
                      translate="no"
                      {...modelIdAttributes(keyModelId(row.key))}
                    >
                      {keyLabel(row.key)}
                    </span>
                    <span class="ov-model-count muted">
                      {text.tokens(row.counted_tokens)}
                      {" · "}
                      {priceText(row)}
                    </span>
                  </li>
                )}
              </For>
            </ul>
            <Show when={models().length + hidden() > modelsShown}>
              <ShowAll
                count={models().length + hidden()}
                controls={listId}
                expanded={all()}
                onToggle={() => setAll((value) => !value)}
              />
            </Show>
            <Show when={all() && watch.problem()}>
              {(problem) => <NoData text={usage.problems[problem()]} />}
            </Show>
            <Show when={all() && !watch.problem() && watch.pending()}>
              <p class="muted" role="status">
                {usage.loading}
              </p>
            </Show>
            <Show when={all() && models().length === allModels && hidden() > 0}>
              <p class="muted">
                {usage.spend.rest(hidden())} {usage.spend.restNarrow}
              </p>
            </Show>
          </div>
        )}
      </Show>
    </RowBlock>
  );
}
