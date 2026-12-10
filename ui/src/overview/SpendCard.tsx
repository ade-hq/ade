// «Расход»: a row with the tokens spent in the period and their share of its
// budget. No source counts them yet, so the demo says «нет данных».
import { Show, createSignal } from "solid-js";
import { DatabaseIcon } from "../shell/icons";
import { strings } from "../strings";
import type { Spend } from "./overview-source";
import { Bar, NoData, RowBlock, noValue, usageTone } from "./parts";

const text = strings.overview.spend;

export function SpendCard(props: { spend: Spend | null }) {
  const [expanded, setExpanded] = createSignal(false);
  const summary = () =>
    props.spend
      ? `${text.tokens(props.spend.tokens)} · ${strings.overview.percent(props.spend.share)}`
      : noValue;
  return (
    <RowBlock
      area="spend"
      icon={<DatabaseIcon />}
      title={text.title}
      qualifier={props.spend ? text.periods[props.spend.period] : undefined}
      summary={summary()}
      expanded={expanded()}
      onToggle={() => setExpanded((open) => !open)}
    >
      <Show
        when={props.spend}
        keyed
        fallback={<NoData text={text.noDataText} />}
      >
        {(spend) => (
          <div class="ov-spend-body">
            <p class="ov-spend-value">
              {text.tokens(spend.tokens)}
              <span class="muted">
                {" "}
                · {strings.overview.percent(spend.share)}
              </span>
            </p>
            <Bar value={spend.share} tone={usageTone(spend.share)} />
          </div>
        )}
      </Show>
    </RowBlock>
  );
}
