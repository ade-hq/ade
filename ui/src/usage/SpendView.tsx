// «Расход»: the tokens adehq recorded from its own role sessions, by project,
// account, model or role (docs/contracts/usage.md 3 and 6.3). Five rows on a
// phone and the rest on a tap; a table of up to a thousand rows on a wide
// window. A row opens in place and asks for its own breakdown.
import { For, Show, createEffect, createSignal, useContext } from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import { modelIdAttributes } from "../clients/model-name";
import { strings } from "../strings";
import { LocalUsage } from "./LocalUsage";
import { SpendMatrix } from "./SpendMatrix";
import {
  Answer,
  Brief,
  Choice,
  Coverage,
  CutName,
  Fold,
  Legend,
  More,
  Price,
  PriceBrief,
  TokenKinds,
  createCuts,
  createLanding,
  firstRows,
} from "./parts";
import {
  breakdowns,
  calendarMonths,
  type Dimension,
  type SpendBreakdown,
} from "./address";
import {
  clientName,
  detailOf,
  keyId,
  keyLabel,
  keyModelId,
  missingLaunches,
  priceText,
} from "./texts";
import {
  UsageSourceContext,
  type Rate,
  type SpendArgs,
  type SpendResult,
  type SpendRow,
} from "./usage-source";

const text = strings.usage.spend;
type Period = SpendArgs["period"];

/** The most rows the core gives; the rest are one row that does not open. */
const allRows = 1_000;

/** Characters of a name a phone's row shows beside its numbers. */
const nameRoom = 15;

/** Client mark, name, project of a role and «удалён». */
function KeyName(props: {
  row: SpendRow;
  scoped: boolean;
  /** Where a phone's row starts the name. */
  cut?: number;
}) {
  const key = () => props.row.key;
  const client = () => {
    const current = key();
    return "client" in current ? current.client : null;
  };
  const project = () => {
    const current = key();
    return current.kind === "role" && !props.scoped
      ? current.project_label
      : null;
  };
  const removed = () => {
    const current = key();
    return "removed" in current && current.removed;
  };
  const literal = () => key().kind === "model" || key().kind === "account";
  return (
    <span class="usage-key" data-kind={key().kind}>
      <Show when={client()}>{(id) => <ClientMark client={id()} />}</Show>
      <span
        class={["usage-name", { "usage-model": key().kind === "model" }]}
        translate={literal() ? "no" : undefined}
        title={keyModelId(key()) ?? keyLabel(key())}
        aria-description={keyModelId(key())}
      >
        <CutName name={keyLabel(key())} cut={props.cut} />
      </span>
      <Show when={key().kind === "account" || key().kind === "model"}>
        <span class="visually-hidden">
          {((id) => (id ? clientName(id) : ""))(client())}
        </span>
      </Show>
      <Show when={project()}>
        {(name) => (
          <span class="usage-key-project muted" title={name()}>
            {name()}
          </span>
        )}
      </Show>
      <Show when={removed()}>
        <span class="usage-chip">{text.removed}</span>
      </Show>
    </span>
  );
}

/** The rows a list shows, the one of what it leaves out apart. */
function split(rows: readonly SpendRow[]) {
  const rest = rows.find((row) => row.key.kind === "rest") ?? null;
  return {
    named: rows.filter((row) => row !== rest),
    rest: rest && rest.key.kind === "rest" ? { rows: rest.key.rows } : null,
    /** The core gives no more than this: the rest does not open. */
    full: rows.length > allRows,
  };
}

function PartRows(props: { rows: readonly SpendRow[]; by: Dimension }) {
  return (
    <For each={props.rows} keyed={(row) => keyId(row.key)}>
      {(row) => (
        <li
          class="usage-part"
          data-usage-row
          tabindex="-1"
          aria-description={keyModelId(row().key)}
        >
          <KeyName row={row()} scoped={props.by === "role"} />
          <span class="usage-count">
            {strings.overview.spend.tokens(row().counted_tokens)}
          </span>
          <span class="usage-sub muted" data-price>
            {priceText(row())}
          </span>
        </li>
      )}
    </For>
  );
}

/** The breakdown of an opened row: a request of its own, five rows first. */
function Breakdown(props: {
  row: SpendRow;
  period: Period;
  scope: string | null;
}) {
  const source = useContext(UsageSourceContext);
  const [all, setAll] = createSignal(false);
  let list: HTMLUListElement | undefined;
  const detail = () => detailOf(props.row.key, props.scope);
  const watch = source.watchSpend(() => {
    const asked = detail();
    return asked === null
      ? null
      : {
          period: props.period,
          by: asked.by,
          filter: asked.filter,
          limit: all() ? allRows : firstRows,
        };
  });
  const land = createLanding(
    () => list,
    () => split(watch.result()?.rows ?? []).named.length,
  );
  return (
    <Show when={detail()}>
      {(asked) => (
        <div class="usage-breakdown" data-breakdown={asked().by}>
          <h3>{text.breakdown[asked().by]}</h3>
          <Answer watch={watch}>
            {(result) => {
              const parts = () => split(result().rows);
              return (
                <>
                  <ul ref={(element) => (list = element)}>
                    <PartRows rows={parts().named} by={asked().by} />
                  </ul>
                  <Show when={parts().rest}>
                    {(rest) => (
                      <Rest
                        count={rest().rows}
                        closed={parts().full}
                        onOpen={() => {
                          setAll(true);
                          land();
                        }}
                      />
                    )}
                  </Show>
                  <Show when={result().unallocated.length > 0}>
                    <ul data-unallocated>
                      <PartRows rows={result().unallocated} by={asked().by} />
                    </ul>
                  </Show>
                  <LocalUsage
                    rows={result().local}
                    showUnknown={hasRows(result())}
                  />
                  <Show when={missingLaunches(result().coverage) > 0}>
                    <p class="muted">
                      {strings.usage.list([
                        text.missing(missingLaunches(result().coverage)),
                        ...(result().coverage.model_filter_ignored
                          ? [text.modelIgnored]
                          : []),
                      ])}
                    </p>
                  </Show>
                </>
              );
            }}
          </Answer>
        </div>
      )}
    </Show>
  );
}

/** «Остальные · N»: opens the rest, or past the core's cap says how to. */
function Rest(props: { count: number; closed: boolean; onOpen: () => void }) {
  return (
    <Show
      when={props.closed}
      fallback={
        <More
          name="rest"
          label={text.rest(props.count)}
          onOpen={props.onOpen}
        />
      }
    >
      <p class="usage-rest" data-rest={props.count}>
        {text.rest(props.count)}
        <span class="muted">{text.restNarrow}</span>
      </p>
    </Show>
  );
}

function RowDetail(props: {
  row: SpendRow;
  rates: readonly Rate[];
  period: Period;
  scope: string | null;
  /** The table's columns already hold the token kinds. */
  wide: boolean;
}) {
  return (
    <div class="usage-detail">
      <p
        class="usage-detail-name"
        {...modelIdAttributes(keyModelId(props.row.key))}
      >
        {keyLabel(props.row.key)}
      </p>
      <Show when={!props.wide}>
        <TokenKinds tokens={props.row.tokens} />
      </Show>
      <p>{text.sessionsWith(props.row.sessions)}</p>
      <Price row={props.row} rates={props.rates} />
      <Show when={props.row.charges}>
        <p class="muted">{text.charges}</p>
      </Show>
      <Breakdown row={props.row} period={props.period} scope={props.scope} />
    </div>
  );
}

interface RowsProps {
  rows: readonly SpendRow[];
  rates: readonly Rate[];
  period: Period;
  scope: string | null;
  open: string | null;
  onToggle: (id: string) => void;
}

/** A phone's rows, one line each: name, tokens and the price in short. */
function SpendLines(props: RowsProps) {
  const cut = createCuts(() => props.rows.map((row) => keyLabel(row.key)));
  return (
    <For each={props.rows} keyed={(row) => keyId(row.key)}>
      {(row) => {
        const id = () => keyId(row().key);
        return (
          <li class="usage-item" data-row={id()}>
            <button
              type="button"
              class="usage-row usage-spend"
              data-usage-row
              aria-expanded={props.open === id() ? "true" : "false"}
              aria-description={keyModelId(row().key)}
              onClick={() => props.onToggle(id())}
            >
              <KeyName
                row={row()}
                scoped={props.scope !== null}
                cut={cut(keyLabel(row().key), nameRoom)}
              />
              <Brief
                short={text.amount(row().counted_tokens)}
                full={strings.overview.spend.tokens(row().counted_tokens)}
              />
              <PriceBrief row={row()} inColumn />
            </button>
            <Show when={props.open === id()}>
              <RowDetail
                row={row()}
                rates={props.rates}
                period={props.period}
                scope={props.scope}
                wide={false}
              />
            </Show>
          </li>
        );
      }}
    </For>
  );
}

const columns = 8;

function SpendCells(props: RowsProps) {
  return (
    <For each={props.rows} keyed={(row) => keyId(row.key)}>
      {(row) => {
        const id = () => keyId(row().key);
        const open = () => props.open === id();
        const tokens = () => row().tokens;
        return (
          <>
            <tr
              class="usage-line"
              data-row={id()}
              data-open={open() ? "" : undefined}
              onClick={(event) => {
                const target = event.target;
                if (target instanceof Element && target.closest("button, a"))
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
                  aria-description={keyModelId(row().key)}
                  onClick={() => props.onToggle(id())}
                >
                  <KeyName row={row()} scoped={props.scope !== null} />
                </button>
              </th>
              <td class="usage-number">{text.amount(row().counted_tokens)}</td>
              <td class="usage-number">{text.amount(tokens().input_tokens)}</td>
              <td class="usage-number">
                {text.amount(tokens().cache_write_tokens)}
              </td>
              <td class="usage-number">
                {text.amount(tokens().cache_read_tokens)}
              </td>
              <td class="usage-number">
                {text.amount(tokens().output_tokens)}
              </td>
              <td data-price>{priceText(row(), true)}</td>
              <td class="usage-number">{strings.number(row().sessions)}</td>
            </tr>
            <Show when={open()}>
              <tr class="usage-detail-line">
                <td colspan={columns}>
                  <RowDetail
                    row={row()}
                    rates={props.rates}
                    period={props.period}
                    scope={props.scope}
                    wide
                  />
                </td>
              </tr>
            </Show>
          </>
        );
      }}
    </For>
  );
}

function SpendTable(props: RowsProps & { rest: number | null }) {
  return (
    <table class="usage-table usage-spend-table" aria-label={text.listLabel}>
      <thead>
        <tr>
          <th scope="col">{text.columns.name}</th>
          <th scope="col" class="usage-number">
            {text.columns.tokens}
          </th>
          <th scope="col" class="usage-number">
            {text.kinds.input}
          </th>
          <th scope="col" class="usage-number">
            {text.kinds.cache_write}
          </th>
          <th scope="col" class="usage-number">
            {text.kinds.cache_read}
          </th>
          <th scope="col" class="usage-number">
            {text.kinds.output}
          </th>
          <th scope="col">{text.columns.price}</th>
          <th scope="col" class="usage-number">
            {text.columns.sessions}
          </th>
        </tr>
      </thead>
      <tbody>
        <SpendCells {...props} />
        <Show when={props.rest !== null}>
          <tr data-rest={props.rest ?? undefined}>
            <th scope="row">{text.rest(props.rest ?? 0)}</th>
            <td colspan={columns - 1} class="muted">
              {text.restNarrow}
            </td>
          </tr>
        </Show>
      </tbody>
    </table>
  );
}

/** The period's sum; its detail needs no request. */
function Total(props: { result: SpendResult }) {
  const [open, setOpen] = createSignal(false);
  const total = () => props.result.total;
  return (
    <div class="usage-item usage-total">
      <Fold
        name="total"
        open={open()}
        onToggle={() => setOpen((shown) => !shown)}
        label={
          <>
            <span class="usage-total-value" data-price>
              {strings.overview.spend.tokens(total().counted_tokens)}
              {" · "}
              {priceText(total())}
            </span>
            <span class="usage-sub muted">{text.noCache}</span>
          </>
        }
      />
      <Show when={open()}>
        <div class="usage-detail">
          <TokenKinds tokens={total().tokens} />
          <p class="muted">{text.cacheNote}</p>
          <p class="muted">{text.footnote}</p>
        </div>
      </Show>
    </div>
  );
}

/** Tokens whose account or model is not known, one row per client. */
function Unallocated(props: RowsProps & { wide: boolean }) {
  const [open, setOpen] = createSignal(false);
  const label = () =>
    text.unallocated(
      strings.overview.spend.tokens(
        props.rows.reduce((sum, row) => sum + row.counted_tokens, 0),
      ),
    );
  return (
    <Show when={props.rows.length > 0}>
      <Show
        when={!props.wide}
        fallback={
          <section class="usage-under" data-unallocated>
            <h3>{label()}</h3>
            <SpendTable {...props} rest={null} />
          </section>
        }
      >
        <div class="usage-item" data-unallocated>
          <Fold
            name="unallocated"
            label={label()}
            open={open()}
            onToggle={() => setOpen((shown) => !shown)}
          />
          <Show when={open()}>
            <ul class="usage-rows">
              <SpendLines {...props} />
            </ul>
          </Show>
        </div>
      </Show>
    </Show>
  );
}

const hasRows = (result: SpendResult) =>
  result.rows.length > 0 || result.unallocated.length > 0;

function MonthCoverage(props: { result: SpendResult }) {
  const text = strings.usage.monthCoverage;
  return (
    <Show when={props.result.month_coverage}>
      {(coverage) => {
        const retained = () => coverage().retained_from;
        const observed = () => {
          const { first_recorded_hour: first, last_recorded_hour: last } =
            coverage();
          return first && last ? text.observed(first, last) : text.empty;
        };
        return (
          <div class="muted usage-month-coverage">
            <Show
              when={retained()}
              fallback={<span>{text.outsideRetention}</span>}
            >
              {(from) => (
                <>
                  <Show when={from() > props.result.from}>
                    <span>{text.retainedFrom(from())}</span>
                  </Show>
                  <span>{observed()}</span>
                </>
              )}
            </Show>
            <Show when={coverage().launch_history_partial}>
              <span>{text.launchHistory}</span>
            </Show>
          </div>
        );
      }}
    </Show>
  );
}

function TaskKindSpend(props: { result: SpendResult }) {
  const labels = strings.usage.taskKindSpend;
  const kinds = strings.usage.modelOutcomes.kinds;
  const rows = () => props.result.task_kinds;
  return (
    <>
      <p class="usage-group">{labels.allTime}</p>
      <Show
        when={rows()?.length}
        fallback={
          <p class="section-empty">
            {rows() ? labels.empty : labels.unavailable}
          </p>
        }
      >
        <table
          class="usage-table usage-task-kind-table"
          aria-label={labels.title}
        >
          <thead>
            <tr>
              <th scope="col">{labels.kind}</th>
              <th scope="col" class="usage-number">
                {labels.tasks}
              </th>
              <th scope="col" class="usage-number">
                {text.columns.tokens}
              </th>
            </tr>
          </thead>
          <tbody>
            <For each={rows()}>
              {(row) => (
                <tr>
                  <th scope="row">{kinds[row.kind]}</th>
                  <td class="usage-number">{strings.number(row.tasks)}</td>
                  <td class="usage-number">
                    {text.amount(row.counted_tokens)}
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
        <p class="muted">
          {labels.priceHint} {labels.scopeHint}
        </p>
      </Show>
    </>
  );
}

export function SpendView(props: {
  scope: string | null;
  period: Period;
  by: SpendBreakdown;
  /** The dimensions this scope can be split by. */
  offered: readonly Dimension[];
  onBy: (by: SpendBreakdown) => void;
  onMonths: (months: readonly string[]) => void;
  wide: boolean;
}) {
  const source = useContext(UsageSourceContext);
  const matrixView = () => props.by === "matrix";
  const taskView = () => props.by === "task-kind";
  const listView = () => !matrixView() && !taskView();
  // Both belong to one question: another period or dimension starts with its
  // first rows and nothing open.
  const question = () => [props.scope ?? "", props.period, props.by].join();
  const [opened, setOpened] = createSignal<{
    question: string;
    row: string;
  } | null>(null);
  const [longFor, setLongFor] = createSignal<string | null>(null);
  const open = () => {
    const current = opened();
    return current?.question === question() ? current.row : null;
  };
  const all = () => longFor() === question();
  let list: HTMLUListElement | undefined;
  const watch = source.watchSpend(() => {
    const selected = props.by;
    const scope =
      props.scope === null ? {} : { filter: { project_id: props.scope } };
    if (selected === "task-kind") {
      return {
        period: "24h",
        by: "project",
        limit: 1,
        task_kinds: true,
        ...scope,
      };
    }
    return {
      period: props.period,
      by: selected === "matrix" ? "project" : selected,
      limit: props.wide || all() || matrixView() ? allRows : firstRows,
      ...(matrixView() ? { matrix: true } : {}),
      ...scope,
    };
  });
  createEffect(watch.result, (result) => {
    if (result)
      props.onMonths(
        result.calendar?.months ?? calendarMonths(Date.parse(result.as_of)),
      );
  });
  const land = createLanding(
    () => list,
    () => split(watch.result()?.rows ?? []).named.length,
  );
  const toggle = (id: string) =>
    setOpened(open() === id ? null : { question: question(), row: id });
  const spent = () => {
    const result = watch.problem() ? undefined : watch.result();
    return listView() && result && hasRows(result) ? result : undefined;
  };
  // Whether the list's last answer drew a total. Without spend there is none,
  // and a stand-in for it would push the switch down for as long as the next
  // answer takes: a press that lasts until it lands loses its click.
  const [drewTotal, setDrewTotal] = createSignal(true);
  createEffect(
    () => (listView() && !watch.problem() ? watch.result() : undefined),
    (result) => {
      if (result) setDrewTotal(hasRows(result));
    },
  );
  return (
    <>
      <Show
        when={spent()}
        fallback={
          // The switch below keeps its place while the answer is on its way.
          <Show
            when={
              drewTotal() && listView() && !watch.problem() && !watch.result()
            }
          >
            <div class="usage-total-wait" />
          </Show>
        }
      >
        {(result) => <Total result={result()} />}
      </Show>
      <Choice<SpendBreakdown>
        label={strings.usage.byLabel}
        options={breakdowns.flatMap<{ id: SpendBreakdown; label: string }>(
          (id) => {
            if (id === "matrix")
              return props.scope === null
                ? [{ id, label: strings.usage.matrix.option }]
                : [];
            if (id === "task-kind")
              return [{ id, label: strings.usage.taskKindSpend.title }];
            return props.offered.includes(id)
              ? [{ id, label: strings.usage.by[id] }]
              : [];
          },
        )}
        value={props.by}
        onChange={props.onBy}
      />
      <Show when={taskView()}>
        <Answer watch={watch}>
          {(result) => <TaskKindSpend result={result()} />}
        </Answer>
      </Show>
      <Show when={matrixView()}>
        <Answer watch={watch}>
          {(result) => (
            <>
              <MonthCoverage result={result()} />
              <Show
                when={result().matrix}
                fallback={
                  <p class="muted">{strings.usage.matrix.unavailable}</p>
                }
              >
                {(matrix) => (
                  <>
                    <Show
                      when={matrix().columns.length > 0}
                      fallback={
                        <Show when={!result().local?.length}>
                          <p class="muted">{text.empty}</p>
                        </Show>
                      }
                    >
                      <SpendMatrix matrix={matrix()} result={result()} />
                    </Show>
                    <LocalUsage
                      rows={result().local}
                      showUnknown={hasRows(result())}
                    />
                    <Coverage coverage={result().coverage} wide={props.wide} />
                  </>
                )}
              </Show>
            </>
          )}
        </Answer>
      </Show>
      <Show when={listView()}>
        <Answer watch={watch} narrow>
          {(result) => {
            const parts = () => split(result().rows);
            const rows = (shown: readonly SpendRow[]): RowsProps => ({
              rows: shown,
              rates: result().rates,
              period: result().period,
              scope: props.scope,
              open: open(),
              onToggle: toggle,
            });
            return (
              <>
                <MonthCoverage result={result()} />
                <Show
                  when={hasRows(result())}
                  fallback={
                    <Show when={!result().local?.length}>
                      <p class="section-empty">
                        <span class="section-empty-title">{text.empty}</span>
                        <span>{text.emptyText}</span>
                      </p>
                    </Show>
                  }
                >
                  <Show
                    when={props.wide}
                    fallback={
                      <div class="usage-list">
                        <Legend text={text.legend} />
                        <ul
                          class="usage-rows"
                          aria-label={text.listLabel}
                          ref={(element) => (list = element)}
                        >
                          <SpendLines {...rows(parts().named)} />
                        </ul>
                        <Show when={parts().rest}>
                          {(rest) => (
                            <Rest
                              count={rest().rows}
                              closed={parts().full}
                              onOpen={() => {
                                setLongFor(question());
                                land();
                              }}
                            />
                          )}
                        </Show>
                      </div>
                    }
                  >
                    <SpendTable
                      {...rows(parts().named)}
                      rest={parts().rest?.rows ?? null}
                    />
                  </Show>
                  <Unallocated
                    {...rows(result().unallocated)}
                    wide={props.wide}
                  />
                </Show>
                <LocalUsage
                  rows={result().local}
                  showUnknown={hasRows(result())}
                />
                <Coverage coverage={result().coverage} wide={props.wide} />
              </>
            );
          }}
        </Answer>
      </Show>
    </>
  );
}
