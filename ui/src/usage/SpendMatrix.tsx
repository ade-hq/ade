import { For, Show, createSignal, onCleanup } from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import type { Common_UsageMatrixAmount } from "../ipc/wire.generated";
import { strings } from "../strings";
import { Choice, More } from "./parts";
import { clientName, keyId, keyLabel, priceShort } from "./texts";
import type { SpendResult } from "./usage-source";

const text = strings.usage.matrix;
const projectBatch = 12;
const accountBatch = 12;
const orders = ["client", "api"] as const;
export type AccountOrder = (typeof orders)[number];

export function accountOrderRank(order: AccountOrder, kind?: string): number {
  return order === "api" && (kind === "api_key" || kind === "prepaid") ? 0 : 1;
}

function Amount(props: { value: Common_UsageMatrixAmount | undefined }) {
  return (
    <Show
      when={props.value}
      fallback={<span aria-label={text.emptyCell}>—</span>}
    >
      {(value) => (
        <>
          <span>{strings.usage.spend.amount(value().counted_tokens)}</span>
          <span class="muted">{priceShort(value(), true)}</span>
        </>
      )}
    </Show>
  );
}

export function SpendMatrix(props: {
  result: SpendResult;
  matrix: NonNullable<SpendResult["matrix"]>;
  accountIds: readonly string[];
  order: AccountOrder;
  onOrder: (order: AccountOrder) => void;
}) {
  const [sort, setSort] = createSignal("total");
  const [page, setPage] = createSignal(0);
  const [shown, setShown] = createSignal(projectBatch);
  const [overflow, setOverflow] = createSignal(false);
  let scroll: HTMLDivElement | undefined;
  const observer = new ResizeObserver(() => {
    if (scroll) setOverflow(scroll.scrollWidth > scroll.clientWidth);
  });
  onCleanup(() => observer.disconnect());
  const columns = () => {
    const ranks = new Map(props.accountIds.map((id, index) => [id, index]));
    return props.matrix.columns
      .map((column, index) => ({ column, index }))
      .sort((a, b) => {
        const rank = ({ column }: typeof a) => {
          const live =
            column.key.kind === "account"
              ? ranks.get(column.key.id)
              : undefined;
          return (
            live ??
            (accountOrderRank(props.order, column.account_kind) === 0
              ? -1
              : ranks.size)
          );
        };
        const client = (item: typeof a) =>
          "client" in item.column.key ? clientName(item.column.key.client) : "";
        return (
          rank(a) - rank(b) ||
          client(a).localeCompare(client(b)) ||
          keyLabel(a.column.key).localeCompare(keyLabel(b.column.key))
        );
      });
  };
  const lastPage = () =>
    Math.max(0, Math.ceil(columns().length / accountBatch) - 1);
  const currentPage = () => Math.min(page(), lastPage());
  const pageColumns = () =>
    columns().slice(
      currentPage() * accountBatch,
      (currentPage() + 1) * accountBatch,
    );
  const rows = () =>
    props.result.rows.map((row, index) => ({
      row,
      cells: new Map(
        props.matrix.rows[index]?.cells.map((cell) => [cell.column, cell]),
      ),
    }));
  const named = () => rows().filter((item) => item.row.key.kind !== "rest");
  const remainder = () => rows().find((item) => item.row.key.kind === "rest");
  const visible = () => {
    const by = sort();
    const column = columns().find(
      (item) => keyId(item.column.key) === by,
    )?.index;
    const tokens = (item: ReturnType<typeof rows>[number]) =>
      column === undefined
        ? item.row.counted_tokens
        : (item.cells.get(column)?.counted_tokens ?? 0);
    const sorted = named()
      .sort(
        (a, b) =>
          (by === "name" ? 0 : tokens(b) - tokens(a)) ||
          keyLabel(a.row.key).localeCompare(keyLabel(b.row.key)),
      )
      .slice(0, shown());
    const rest = remainder();
    return rest ? [...sorted, rest] : sorted;
  };
  const sortButton = (id: string, label: string) => (
    <button
      type="button"
      class="usage-matrix-sort"
      title={label}
      onClick={() => setSort(id)}
    >
      {label}
    </button>
  );

  return (
    <section class="usage-matrix" aria-label={text.title}>
      <div class="usage-matrix-controls">
        <Choice
          label={text.order}
          value={props.order}
          options={orders.map((id) => ({ id, label: text[id] }))}
          onChange={(next) => {
            props.onOrder(next);
            setPage(0);
          }}
        />
        <Show when={lastPage() > 0}>
          <div
            class="segmented usage-choice"
            role="group"
            aria-label={text.accounts}
          >
            <button
              type="button"
              disabled={currentPage() === 0}
              onClick={() => setPage(currentPage() - 1)}
            >
              {text.previous}
            </button>
            <button
              type="button"
              disabled={currentPage() === lastPage()}
              onClick={() => setPage(currentPage() + 1)}
            >
              {text.next}
            </button>
          </div>
        </Show>
      </div>
      <p class="muted">{text.legend}</p>
      <Show when={overflow()}>
        <p class="muted">{text.scrollHint}</p>
      </Show>
      <div
        class="usage-matrix-scroll"
        role="region"
        aria-label={text.scroll}
        tabindex="0"
        ref={(element) => {
          scroll = element;
          observer.observe(element);
        }}
      >
        <table
          class="usage-table usage-matrix-table"
          ref={(element) => observer.observe(element)}
        >
          <thead>
            <tr>
              <th
                scope="col"
                aria-sort={sort() === "name" ? "ascending" : undefined}
              >
                {sortButton("name", text.project)}
              </th>
              <th
                scope="col"
                aria-sort={sort() === "total" ? "descending" : undefined}
              >
                {sortButton("total", text.total)}
              </th>
              <For each={pageColumns()}>
                {({ column }) => (
                  <th
                    scope="col"
                    data-account-heading={
                      column.key.kind === "account" ? "" : undefined
                    }
                    aria-sort={
                      sort() === keyId(column.key) ? "descending" : undefined
                    }
                  >
                    <Show
                      when={"client" in column.key ? column.key.client : null}
                    >
                      {(client) => <ClientMark client={client()} />}
                    </Show>
                    {sortButton(keyId(column.key), keyLabel(column.key))}
                    <Show when={"removed" in column.key && column.key.removed}>
                      <span class="usage-chip">
                        {strings.usage.spend.removed}
                      </span>
                    </Show>
                  </th>
                )}
              </For>
            </tr>
          </thead>
          <tbody>
            <For each={visible()}>
              {({ row, cells }) => (
                <tr>
                  <th scope="row">
                    <span
                      class="usage-matrix-project"
                      title={keyLabel(row.key)}
                    >
                      {keyLabel(row.key)}
                    </span>
                    <Show when={"removed" in row.key && row.key.removed}>
                      <span class="usage-chip">
                        {strings.usage.spend.removed}
                      </span>
                    </Show>
                  </th>
                  <td>
                    <Amount value={row} />
                  </td>
                  <For each={pageColumns()}>
                    {({ index }) => (
                      <td>
                        <Amount value={cells.get(index)} />
                      </td>
                    )}
                  </For>
                </tr>
              )}
            </For>
          </tbody>
          <tfoot>
            <tr>
              <th scope="row">{text.total}</th>
              <td>
                <Amount value={props.result.total} />
              </td>
              <For each={pageColumns()}>
                {({ column }) => (
                  <td>
                    <Amount value={column} />
                  </td>
                )}
              </For>
            </tr>
          </tfoot>
        </table>
      </div>
      <Show when={named().length > shown()}>
        <More
          name="matrix-projects"
          label={text.more}
          onOpen={() => setShown(shown() + projectBatch)}
        />
      </Show>
    </section>
  );
}
