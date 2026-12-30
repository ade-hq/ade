import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  useContext,
} from "solid-js";
import { modelIdAttributes } from "../clients/model-name";
import { ChevronRight, DatabaseIcon, QuestionIcon } from "../shell/icons";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { usageHref } from "../usage/address";
import { PriceBrief, TokenKinds } from "../usage/parts";
import { allTokens, keyLabel, keyModelId } from "../usage/texts";
import { UsageSourceContext } from "../usage/usage-source";
import { NoData, RowBlock, ShowAll } from "./parts";

const text = strings.overview.spend;
const usage = strings.usage;

const modelsShown = 3;
/** The maximum breakdown size supported by the core. */
const allModels = 1_000;

export function SpendCard(props: { projectId: string; open: boolean }) {
  const source = useContext(UsageSourceContext);
  const [expanded, setExpanded] = createSignal(false);
  const [all, setAll] = createSignal(false);
  const [priceHelp, setPriceHelp] = createSignal(false);
  const listId = createUniqueId();
  const helpId = createUniqueId();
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
    return result &&
      (result.total.sessions > 0 || allTokens(result.total.tokens) > 0)
      ? result
      : undefined;
  };
  const models = createMemo(
    () => spent()?.rows.filter((row) => row.key.kind === "model") ?? [],
  );
  const rows = createMemo(() =>
    [
      ...models().slice(0, all() ? allModels : modelsShown),
      ...(spent()?.unallocated ?? []).filter(
        (row) => row.key.kind === "no_model",
      ),
    ].sort((a, b) => b.counted_tokens - a.counted_tokens),
  );
  const hidden = () => {
    const key = spent()?.rows.find((row) => row.key.kind === "rest")?.key;
    return key?.kind === "rest" ? key.rows : 0;
  };
  const summary = () => {
    const total = spent()?.total;
    if (!total) return without();
    const tokens = text.tokens(total.counted_tokens);
    return expanded()
      ? tokens
      : [
          tokens,
          ...models()
            .slice(0, modelsShown)
            .map((row) => keyLabel(row.key)),
        ].join(" · ");
  };
  const without = () => {
    const problem = watch.problem();
    if (problem) return usage.problems[problem];
    return watch.result() ? usage.spend.emptyText : usage.loading;
  };
  const href = () => usageHref("limits", { scope: props.projectId });
  const columns = usage.spend.columns;
  return (
    <RowBlock
      area="spend"
      icon={<DatabaseIcon />}
      title={text.title}
      qualifier={text.period}
      summary={summary()}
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
        {(result) => {
          const total = () => result().total;
          const unpriced = () => total().equivalent.unpriced_tokens;
          return (
            <div class="ov-spend-body">
              <table class="ov-spend-table" aria-label={usage.spend.listLabel}>
                <thead>
                  <tr>
                    <th scope="col">{text.modelShare}</th>
                    <th scope="col">{columns.tokens}</th>
                    <th scope="col">{columns.sessions}</th>
                    <th scope="col">
                      <button
                        type="button"
                        class="ov-price-help"
                        aria-expanded={priceHelp() ? "true" : "false"}
                        aria-controls={helpId}
                        onClick={() => setPriceHelp((open) => !open)}
                      >
                        {text.apiPrices}
                        <QuestionIcon />
                      </button>
                    </th>
                  </tr>
                </thead>
                <tbody id={listId}>
                  <For each={rows()}>
                    {(row) => {
                      const counted = () => total().counted_tokens;
                      const share = () =>
                        counted() > 0 ? row.counted_tokens / counted() : 0;
                      return (
                        <tr class="ov-spend-model">
                          <th scope="row">
                            <span
                              class="ov-spend-model-name"
                              translate={
                                row.key.kind === "model" ? "no" : undefined
                              }
                              {...modelIdAttributes(keyModelId(row.key))}
                            >
                              {keyLabel(row.key)}
                            </span>
                            <span class="ov-token-share">
                              <span class="ov-token-track" aria-hidden="true">
                                <span
                                  style={{ width: `${String(share() * 100)}%` }}
                                />
                              </span>
                              <span>
                                {strings.portion(row.counted_tokens, counted())}
                              </span>
                            </span>
                          </th>
                          <td>{usage.spend.amount(row.counted_tokens)}</td>
                          <td>{strings.number(row.sessions)}</td>
                          <td>
                            <PriceBrief row={row} inColumn />
                          </td>
                        </tr>
                      );
                    }}
                  </For>
                </tbody>
                <tfoot>
                  <tr>
                    <th scope="row" colspan={3}>
                      {text.total}
                    </th>
                    <td>
                      <PriceBrief row={total()} inColumn />
                    </td>
                  </tr>
                </tfoot>
              </table>
              <div
                class="ov-price-explanation"
                id={helpId}
                hidden={!priceHelp()}
              >
                <p>{text.priceHelp}</p>
                <Show when={unpriced() > 0}>
                  <p>
                    {text.unpriced(
                      strings.portion(unpriced(), allTokens(total().tokens)),
                    )}
                  </p>
                </Show>
              </div>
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
              <Show
                when={all() && models().length >= allModels && hidden() > 0}
              >
                <p class="muted">
                  {usage.spend.rest(hidden())} {usage.spend.restNarrow}
                </p>
              </Show>
              <details class="ov-spend-details">
                <summary>{text.details}</summary>
                <TokenKinds tokens={total().tokens} />
                <p class="muted">{text.cacheNote}</p>
              </details>
            </div>
          );
        }}
      </Show>
    </RowBlock>
  );
}
