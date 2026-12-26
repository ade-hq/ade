// «Лимиты проекта»: the accounts the project draws on and their limit windows
// (docs/contracts/usage.md 6.2). The arrow opens «Лимиты» for the project.
// ADE-206 brings in the card the owner chose in ADE-201: one row per account,
// a ring per window, in the order of limit-rings.ts.
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  untrack,
  useContext,
} from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import type { Common_Terminal } from "../ipc/wire.generated";
import { ArrowRight } from "../shell/icons";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { usageHref } from "../usage/address";
import { StaleChip } from "../usage/parts";
import { readsOnOpen } from "../usage/refresh";
import { hasLimitWindows, readingText, type LimitWindow } from "../usage/texts";
import {
  UsageSourceContext,
  type LimitsAccount,
  type LimitsWatch,
} from "../usage/usage-source";
import { goesOnLine } from "./limit-move";
import {
  accountWindows,
  runningAccounts,
  shownAccounts,
  windowRing,
  worstFirst,
} from "./limit-rings";
import { LimitRing } from "./LimitRing";
import { Card, ListPreview, NoData, ShowAll } from "./parts";

const text = strings.overview.limits;
const usage = strings.usage;

/** Rows the card has room for. */
const accountsShown = 3;
const movesShown = 2;

function WindowRing(props: {
  window: LimitWindow;
  among: readonly LimitWindow[];
}) {
  const ring = createMemo(() => windowRing(props.window, props.among));
  return (
    <LimitRing
      name={ring().name}
      percent={ring().percent}
      reached={ring().reached}
      resetsAt={ring().resetsAt}
      note={ring().note}
      end={ring().end}
      forecast={props.window.forecast}
    />
  );
}

/** One account: its name on a line of its own, its windows side by side. */
function AccountRow(props: { account: LimitsAccount; watch: LimitsWatch }) {
  const readings = createMemo(() => accountWindows(props.account.reading));
  const reading = () => props.watch.reading(props.account.account_id);
  const status = () =>
    reading()
      ? usage.limits.reading
      : (readingText(props.account.reading, props.account.client)?.text ??
        usage.limits.noWindow);
  return (
    <li class="ov-limit" data-account={props.account.account_id}>
      <span class="ov-limit-who">
        <ClientMark client={props.account.client} />
        <span class="ov-limit-name" translate="no" title={props.account.label}>
          {props.account.label}
        </span>
        <Show when={hasLimitWindows(props.account.reading)}>
          <StaleChip reading={props.account.reading} />
        </Show>
      </span>
      <Show
        when={readings().length > 0}
        fallback={<span class="ov-limit-text muted">{status()}</span>}
      >
        <div class="ov-limit-windows">
          <For each={readings()} keyed={(window) => window.name}>
            {(window) => <WindowRing window={window()} among={readings()} />}
          </For>
        </div>
      </Show>
    </li>
  );
}

export function LimitsCard(props: {
  projectId: string;
  /** The block is on screen: only then it asks and reads. */
  open: boolean;
  /** «Лимиты проекта» unless named otherwise, as under the roster. */
  title?: string;
  /** Offer the full account list on «Обзор». */
  showAll?: boolean;
  /**
   * All tabs of the project, for the sessions started by hand and the agents
   * that went on with another account.
   */
  terminals?: readonly Common_Terminal[];
}) {
  const source = useContext(UsageSourceContext);
  const watch = source.watchLimits(() =>
    props.open ? { projectId: props.projectId, reads: "project" } : null,
  );
  const [all, setAll] = createSignal(false);
  const [visit, setVisit] = createSignal<{
    cached: ReturnType<LimitsWatch["result"]>;
  }>({ cached: undefined });
  createEffect(
    () => [props.projectId, props.open] as const,
    ([, open]) => {
      if (open) {
        setVisit({ cached: untrack(watch.result) });
        setAll(false);
      }
    },
  );
  const listId = createUniqueId();
  const agents = () => ({
    projectId: props.projectId,
    terminals: props.terminals,
  });
  const ordered = createMemo<{
    projectId: string;
    rows: LimitsAccount[];
    visit: ReturnType<typeof visit>;
    settled: boolean;
  } | null>((previous) => {
    if (!props.open) return null;
    const result = watch.result();
    if (!result) return null;
    const projectId = props.projectId;
    const linked = result.accounts.filter(
      (account) => account.place !== "other",
    );
    const candidates = shownAccounts(result.accounts, linked, props.terminals);
    const opening = visit();
    if (
      previous?.projectId !== projectId ||
      previous.visit !== opening ||
      !previous.settled ||
      previous.rows.length === 0
    ) {
      return {
        projectId,
        rows: worstFirst(candidates, agents()),
        visit: opening,
        settled: result !== opening.cached,
      };
    }
    const remaining = new Map(candidates.map((row) => [row.account_id, row]));
    const rows = previous.rows.flatMap(({ account_id }) => {
      const row = remaining.get(account_id);
      remaining.delete(account_id);
      return row ? [row] : [];
    });
    const updated = [...rows, ...remaining.values()];
    const working = runningAccounts(updated, agents());
    return {
      ...previous,
      rows: [
        ...updated.filter((row) => working.has(row.account_id)),
        ...updated.filter((row) => !working.has(row.account_id)),
      ],
    };
  });
  const accounts = () => ordered()?.rows ?? [];
  // The watch reads the project's own accounts on open (usage.md 2.6). One that
  // only a session started by hand brings here is read by the card, once.
  const asked = new Set<string>();
  createEffect(
    () =>
      props.open
        ? accounts().filter(
            (account) => account.place === "other" && readsOnOpen(account),
          )
        : null,
    (unread) => {
      if (!unread) {
        asked.clear();
        return;
      }
      for (const { account_id } of unread) {
        if (asked.has(account_id)) continue;
        asked.add(account_id);
        watch.read(account_id);
      }
    },
  );
  const previewSize = () => {
    const working = runningAccounts(accounts(), agents());
    return Math.max(
      accounts().length > accountsShown ? accountsShown - 1 : accountsShown,
      accounts().filter(({ account_id }) => working.has(account_id)).length,
    );
  };
  const shown = () => (all() ? accounts() : accounts().slice(0, previewSize()));
  const hidden = () => accounts().length - shown().length;
  const href = () => usageHref("limits", { scope: props.projectId });
  // The reading comes anew when a window resets, so the row leaves with its limit.
  const movedOn = createMemo(() => {
    const result = watch.result();
    if (!result) return [];
    const label = (id: string) =>
      result.accounts.find((account) => account.account_id === id)?.label;
    return (props.terminals ?? []).flatMap((terminal) => {
      const line = goesOnLine(terminal, label, Date.parse(result.as_of));
      return line ? [{ id: terminal.id, line }] : [];
    });
  });
  return (
    <Card
      area="limits"
      title={props.title ?? text.title}
      head={
        <a
          class="icon-button"
          href={href()}
          aria-label={usage.card.allLimits}
          title={usage.card.allLimits}
          onClick={(event) => followInApp(event, href())}
        >
          <ArrowRight />
        </a>
      }
    >
      <Show
        when={!watch.problem()}
        fallback={<NoData text={problemText(watch)} />}
      >
        <Show
          when={watch.result()}
          fallback={
            <p class="muted ov-empty" role="status">
              {usage.loading}
            </p>
          }
        >
          <Show
            when={accounts().length > 0}
            fallback={<NoData title={text.none} text={text.noneText} />}
          >
            <ul class="ov-limit-list" id={listId}>
              <For each={shown()} keyed={(account) => account.account_id}>
                {(account) => <AccountRow account={account()} watch={watch} />}
              </For>
              <Show when={!props.showAll && hidden() > 0}>
                <li class="ov-limit ov-limit-more muted">
                  {strings.overview.more(hidden())}
                </li>
              </Show>
            </ul>
            <Show when={movedOn().length > 0}>
              <ListPreview count={movedOn().length} initial={movesShown}>
                {(limit, id) => (
                  <ul class="ov-limit-moves" id={id}>
                    <For
                      each={movedOn().slice(0, limit())}
                      keyed={(row) => row.id}
                    >
                      {(row) => <li>{row().line}</li>}
                    </For>
                  </ul>
                )}
              </ListPreview>
            </Show>
            <Show when={props.showAll && accounts().length > previewSize()}>
              <div class="ov-limit-actions">
                <ShowAll
                  count={accounts().length}
                  controls={listId}
                  expanded={all()}
                  onToggle={() => setAll((value) => !value)}
                />
              </div>
            </Show>
          </Show>
        </Show>
      </Show>
    </Card>
  );
}

function problemText(watch: LimitsWatch): string {
  const problem = watch.problem();
  return problem ? usage.problems[problem] : "";
}
