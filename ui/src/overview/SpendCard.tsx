// «Расход»: the project's tokens over seven days and what they would cost at
// API prices, as a row; opened, the token kinds and the top three models
// (docs/contracts/usage.md 6.4).
import { For, Show, createSignal, useContext } from "solid-js";
import { ChevronRight, DatabaseIcon } from "../shell/icons";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { usageHref } from "../usage/address";
import { TokenKinds } from "../usage/parts";
import { keyLabel, priceShort, priceText } from "../usage/texts";
import { UsageSourceContext } from "../usage/usage-source";
import { NoData, RowBlock, noValue } from "./parts";

const text = strings.overview.spend;
const usage = strings.usage;

/** Models the open row names. */
const modelsShown = 3;

export function SpendCard(props: { projectId: string; open: boolean }) {
  const source = useContext(UsageSourceContext);
  const [expanded, setExpanded] = createSignal(false);
  const watch = source.watchSpend(() =>
    props.open
      ? {
          period: "7d",
          by: "model",
          filter: { project_id: props.projectId },
          limit: modelsShown,
        }
      : null,
  );
  const spent = () => {
    const result = watch.problem() ? undefined : watch.result();
    return result && result.total.sessions + result.total.counted_tokens > 0
      ? result
      : undefined;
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
            <ul class="ov-model-list">
              <For
                each={result().rows.filter((row) => row.key.kind === "model")}
              >
                {(row) => (
                  <li class="ov-model">
                    <span
                      class="ov-model-name"
                      translate="no"
                      title={keyLabel(row.key)}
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
          </div>
        )}
      </Show>
    </RowBlock>
  );
}
