import { For, Show, createSignal, onSettled, useContext } from "solid-js";
import { ClientMark, ClientName } from "../clients/ClientMark";
import { strings } from "../strings";
import type { Period } from "./address";
import {
  Answer,
  Brief,
  Coverage,
  CutName,
  Fold,
  Legend,
  More,
  Price,
  PriceBrief,
  TokenKinds,
  createCuts,
  firstRows,
  focusRow,
} from "./parts";
import { ModelOutcomes, OutcomeCounts } from "./ModelOutcomes";
import { LocalUsage } from "./LocalUsage";
import { clientName, modelLabel, modelLabelTitle, priceText } from "./texts";
import { UsageSourceContext, type ModelRow, type Rate } from "./usage-source";

const text = strings.usage.models;
const spend = strings.usage.spend;

type Kind = ModelRow["kinds"][number];

/** Characters of a name a phone's row shows beside its three numbers. */
const nameRoom = 13;

const modelId = (model: ModelRow) => `${model.client}:${model.model ?? ""}`;
function ModelName(props: {
  model: ModelRow;
  /** Where a phone's row starts the name. */
  cut?: number;
}) {
  return (
    <span
      class="usage-name"
      translate={props.model.model === null ? undefined : "no"}
      title={modelLabelTitle(props.model)}
    >
      <CutName name={modelLabel(props.model)} cut={props.cut} />
    </span>
  );
}

/**
 * Every role key the model ran under with the model's own measures, five
 * before «Ещё N».
 */
function Kinds(props: { kinds: readonly Kind[]; rates: readonly Rate[] }) {
  const [all, setAll] = createSignal(false);
  let list: HTMLUListElement | undefined;
  const shown = () => (all() ? props.kinds : props.kinds.slice(0, firstRows));
  const hidden = () => props.kinds.length - shown().length;
  return (
    <div class="usage-breakdown" data-breakdown="kinds">
      <h3>{text.kinds}</h3>
      <ul ref={(element) => (list = element)}>
        <For each={shown()} keyed={(kind) => kind.kind.key}>
          {(kind) => (
            <li class="usage-part" data-usage-row tabindex="-1">
              <span class="usage-name usage-model" translate="no">
                {kind().kind.key}
              </span>
              <span class="usage-count">{spend.sessions(kind().sessions)}</span>
              <span class="usage-sub muted">
                {[
                  text.hours(kind().usage_hours),
                  text.roles(kind().roles),
                  text.projects(kind().projects),
                ].join(" · ")}
              </span>
              <span class="usage-sub">
                {strings.overview.spend.tokens(kind().counted_tokens)}{" "}
                <span class="muted">{spend.noCache}</span>
              </span>
              <TokenKinds tokens={kind().tokens} />
              <Price row={kind()} rates={props.rates} part />
            </li>
          )}
        </For>
      </ul>
      <Show when={hidden() > 0}>
        <More
          name="kinds"
          label={text.moreKinds(hidden())}
          onOpen={() => {
            setAll(true);
            onSettled(() => focusRow(list, firstRows));
          }}
        />
      </Show>
    </div>
  );
}

function ModelDetail(props: { model: ModelRow; rates: readonly Rate[] }) {
  return (
    <div class="usage-detail">
      <p
        class="usage-detail-name"
        translate={props.model.model === null ? undefined : "no"}
      >
        {modelLabel(props.model)}
      </p>
      <Show
        when={
          props.model.model && props.model.model !== modelLabel(props.model)
        }
      >
        <p class="usage-model muted" translate="no">
          {props.model.model}
        </p>
      </Show>
      <p>{spend.sessionsWith(props.model.sessions)}</p>
      <div>
        <p>{text.hours(props.model.usage_hours)}</p>
        <p class="muted">{text.hoursNote}</p>
      </div>
      <p>
        {text.roles(props.model.roles)}
        {" · "}
        {text.projects(props.model.projects)}
      </p>
      <TokenKinds tokens={props.model.tokens} />
      <Price row={props.model} rates={props.rates} />
      <Show when={props.model.tasks}>
        {(tasks) => <OutcomeCounts measures={tasks()} />}
      </Show>
      <Kinds kinds={props.model.kinds} rates={props.rates} />
    </div>
  );
}

interface ModelsProps {
  models: readonly ModelRow[];
  rates: readonly Rate[];
  open: string | null;
  onToggle: (id: string) => void;
}

function ModelList(props: ModelsProps) {
  const [all, setAll] = createSignal(false);
  let list: HTMLUListElement | undefined;
  const shown = () => (all() ? props.models : props.models.slice(0, firstRows));
  const hidden = () => props.models.length - shown().length;
  const cut = createCuts(() => props.models.map(modelLabel));
  return (
    <div class="usage-list">
      <Legend text={text.legend} />
      <ul
        class="usage-rows"
        data-numbers="3"
        aria-label={text.listLabel}
        ref={(element) => (list = element)}
      >
        <For each={shown()} keyed={modelId}>
          {(model) => (
            <li class="usage-item" data-model={modelId(model())}>
              <button
                type="button"
                class="usage-row usage-spend"
                data-usage-row
                aria-expanded={
                  props.open === modelId(model()) ? "true" : "false"
                }
                onClick={() => props.onToggle(modelId(model()))}
              >
                <span class="usage-key">
                  <ClientMark client={model().client} />
                  <ModelName
                    model={model()}
                    cut={cut(modelLabel(model()), nameRoom)}
                  />
                  <span class="visually-hidden">
                    {clientName(model().client)}
                  </span>
                </span>
                <Brief
                  short={strings.number(model().sessions)}
                  full={spend.sessions(model().sessions)}
                />
                <Brief
                  short={spend.amount(model().counted_tokens)}
                  full={strings.overview.spend.tokens(model().counted_tokens)}
                />
                <PriceBrief row={model()} />
              </button>
              <Show when={props.open === modelId(model())}>
                <ModelDetail model={model()} rates={props.rates} />
              </Show>
            </li>
          )}
        </For>
      </ul>
      <Show when={hidden() > 0}>
        <More
          name="models"
          label={text.more(hidden())}
          onOpen={() => {
            setAll(true);
            onSettled(() => focusRow(list, firstRows));
          }}
        />
      </Show>
    </div>
  );
}

const columns = 8;

function ModelTable(props: ModelsProps) {
  return (
    <table class="usage-table usage-models-table" aria-label={text.listLabel}>
      <thead>
        <tr>
          <th scope="col">{text.columns.model}</th>
          <th scope="col">{text.columns.client}</th>
          <th scope="col" class="usage-number">
            {spend.columns.sessions}
          </th>
          <th scope="col" class="usage-number" title={text.hoursNote}>
            {text.columns.hours}
          </th>
          <th scope="col" class="usage-number">
            {text.columns.roles}
          </th>
          <th scope="col" class="usage-number">
            {text.columns.projects}
          </th>
          <th scope="col" class="usage-number">
            {spend.columns.tokens}
          </th>
          <th scope="col" title={text.priceGuide}>
            {spend.columns.price}
          </th>
        </tr>
      </thead>
      <tbody>
        <For each={props.models} keyed={modelId}>
          {(model) => {
            const id = () => modelId(model());
            const open = () => props.open === id();
            return (
              <>
                <tr
                  class="usage-line"
                  data-model={id()}
                  data-open={open() ? "" : undefined}
                  onClick={(event) => {
                    const target = event.target;
                    if (
                      target instanceof Element &&
                      target.closest("button, a")
                    )
                      return;
                    props.onToggle(id());
                  }}
                >
                  <th scope="row">
                    <button
                      type="button"
                      class="usage-open"
                      data-usage-row
                      aria-expanded={open() ? "true" : "false"}
                      onClick={() => props.onToggle(id())}
                    >
                      <ModelName model={model()} />
                    </button>
                  </th>
                  <td>
                    <ClientName client={model().client}>
                      {clientName(model().client)}
                    </ClientName>
                  </td>
                  <td class="usage-number">
                    {strings.number(model().sessions)}
                  </td>
                  <td class="usage-number">
                    {strings.number(model().usage_hours)}
                  </td>
                  <td class="usage-number">{strings.number(model().roles)}</td>
                  <td class="usage-number">
                    {strings.number(model().projects)}
                  </td>
                  <td class="usage-number">
                    {spend.amount(model().counted_tokens)}
                  </td>
                  <td data-price title={text.priceGuide}>
                    {priceText(model())}
                  </td>
                </tr>
                <Show when={open()}>
                  <tr class="usage-detail-line">
                    <td colspan={columns}>
                      <ModelDetail model={model()} rates={props.rates} />
                    </td>
                  </tr>
                </Show>
              </>
            );
          }}
        </For>
      </tbody>
    </table>
  );
}

/** Why there is no rating: one line on a phone, its whole text on a tap. */
export function NoRating(props: { wide: boolean }) {
  const [open, setOpen] = createSignal(false);
  return (
    <Show
      when={!props.wide}
      fallback={<p class="muted usage-no-rating">{text.noRating}</p>}
    >
      <Fold
        name="no-rating"
        class={["usage-no-rating", { "usage-whole": open() }]}
        label={text.noRating}
        open={open()}
        onToggle={() => setOpen((shown) => !shown)}
      />
    </Show>
  );
}

export function ModelsView(props: {
  scope: string | null;
  period: Period;
  wide: boolean;
}) {
  const source = useContext(UsageSourceContext);
  const watch = source.watchModels(() => ({
    period: props.period,
    ...(props.scope === null ? {} : { filter: { project_id: props.scope } }),
  }));
  // Another period or project starts with nothing open, as in «Расход».
  const question = () => [props.scope ?? "", props.period].join();
  const [opened, setOpened] = createSignal<{
    question: string;
    model: string;
  } | null>(null);
  const open = () => {
    const current = opened();
    return current?.question === question() ? current.model : null;
  };
  const toggle = (id: string) =>
    setOpened(open() === id ? null : { question: question(), model: id });
  return (
    <>
      <Answer watch={watch} narrow>
        {(result) => {
          const outcomes = () => {
            const data = result().outcomes;
            return data.state === "available" ? data : null;
          };
          const rows = (): ModelsProps => ({
            models: result().models,
            rates: result().rates,
            open: open(),
            onToggle: toggle,
          });
          return (
            <>
              <Show when={outcomes()} fallback={<NoRating wide={props.wide} />}>
                {(outcome) => (
                  <ModelOutcomes
                    outcomes={outcome()}
                    models={result().models}
                  />
                )}
              </Show>
              <Show
                when={result().models.length > 0}
                fallback={
                  <Show when={!result().local?.length}>
                    <p class="section-empty">
                      <span class="section-empty-title">{text.empty}</span>
                      <span>{spend.emptyText}</span>
                    </p>
                  </Show>
                }
              >
                <>
                  <p class="usage-note muted">{text.priceGuide}</p>
                  <Show when={props.wide} fallback={<ModelList {...rows()} />}>
                    <ModelTable {...rows()} />
                  </Show>
                </>
              </Show>
              <LocalUsage rows={result().local} />
              <Coverage coverage={result().coverage} wide={props.wide} />
            </>
          );
        }}
      </Answer>
    </>
  );
}
