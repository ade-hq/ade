import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  useContext,
} from "solid-js";
import { modelIdAttributes } from "../clients/model-name";
import {
  ChevronDown,
  ChevronRight,
  DatabaseIcon,
  QuestionIcon,
} from "../shell/icons";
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
const previewLengths = [modelsShown, 2, 1, 0];

function ModelPreview(props: { names: readonly string[]; remaining: number }) {
  const labels = createMemo(() =>
    previewLengths.map((length) => {
      const names = props.names.slice(0, length);
      const remaining = props.remaining + props.names.length - names.length;
      return [
        ...names,
        ...(remaining ? [text.moreModels(remaining)] : []),
      ].join(" · ");
    }),
  );
  const [index, setIndex] = createSignal(previewLengths.length - 1);
  let line!: HTMLSpanElement;

  onSettled(() => {
    const options = [...line.querySelectorAll("[data-model-preview]")];
    const measure = () => {
      const available = line.getBoundingClientRect().width;
      const fitting = options.findIndex(
        (option) => option.getBoundingClientRect().width <= available,
      );
      setIndex(fitting < 0 ? options.length - 1 : fitting);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(line);
    for (const option of options) observer.observe(option);
    measure();
    onCleanup(() => observer.disconnect());
  });

  return (
    <span class="ov-spend-model-preview" ref={(element) => (line = element)}>
      <span aria-hidden="true" class="ov-spend-model-measure">
        <For each={previewLengths}>
          {(_, index) => <span data-model-preview={labels()[index()]} />}
        </For>
      </span>
      <span title={labels()[0]}>{labels()[index()]}</span>
    </span>
  );
}

export function SpendCard(props: {
  projectId: string;
  open: boolean;
  onPanelHeight: (height: number) => void;
}) {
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
  const names = createMemo(() =>
    models()
      .slice(0, modelsShown)
      .map((row) => keyLabel(row.key)),
  );
  const otherModels = () => models().length - names().length + hidden();
  const hasModels = () => names().length + otherModels() > 0;
  let panel!: HTMLDivElement;
  let totalLine!: HTMLSpanElement;

  onSettled(() => {
    const measure = () => {
      const height = panel.getBoundingClientRect().height;
      const closedModelLine = hasModels()
        ? totalLine.getBoundingClientRect().height
        : 0;
      props.onPanelHeight(height > 0 ? height - closedModelLine : 0);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(panel);
    observer.observe(totalLine);
    measure();
    onCleanup(() => observer.disconnect());
  });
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
      titleNote={text.period}
      summary={
        <>
          <span
            class="ov-spend-token-total"
            ref={(element) => (totalLine = element)}
          >
            <Show when={spent()} fallback={without()}>
              {(result) => text.tokens(result().total.counted_tokens)}
            </Show>
          </span>
          <Show when={!expanded() && hasModels()}>
            <ModelPreview names={names()} remaining={otherModels()} />
          </Show>
        </>
      }
      expanded={expanded()}
      onToggle={() => setExpanded((open) => !open)}
      panelRef={(element) => (panel = element)}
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
                        <span>{text.apiPrices}</span>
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
                <summary>
                  <ChevronDown />
                  {text.details}
                </summary>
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
