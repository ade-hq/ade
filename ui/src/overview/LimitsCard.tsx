// «Лимиты проекта»: the accounts the project draws on and their limit windows
// (docs/contracts/usage.md 6.2). The arrow opens «Лимиты» for the project.
import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  useContext,
} from "solid-js";
import { activeConcept } from "../shell/concept";
import { ArrowRight } from "../shell/icons";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { usageHref } from "../usage/address";
import {
  classWindow,
  readingText,
  rowWindow,
  windowName,
  windowView,
} from "../usage/texts";
import {
  UsageSourceContext,
  type LimitsAccount,
  type LimitsWatch,
} from "../usage/usage-source";
import { Bar, Card, NoData, ShowAll, usageTone } from "./parts";
import { StageAccountRow, worstFirst } from "./StageLimits";

const text = strings.overview.limits;
const usage = strings.usage;

const windows = ["five_hour", "week"] as const;
type LimitWindow = NonNullable<ReturnType<typeof classWindow>>;

/** Rows the card has room for. */
const accountsShown = 3;

function WindowRow(props: { window: LimitWindow }) {
  const view = createMemo(() => windowView(props.window));
  const percent = () => view().percent;
  const detail = () =>
    usage.list([view().note, view().end].filter((part) => part !== null));
  return (
    <div class="ov-limit-window">
      <span>{windowName(props.window)}</span>
      <Show when={percent() !== null}>
        <Bar value={percent() ?? 0} tone={usageTone(percent() ?? 0)} />
        <span class="ov-limit-value">{strings.percentOf(percent() ?? 0)}</span>
      </Show>
      <Show when={detail()}>
        {(label) => <span class="ov-limit-detail muted">{label()}</span>}
      </Show>
    </div>
  );
}

function AccountRow(props: { account: LimitsAccount; watch: LimitsWatch }) {
  const readings = createMemo(() => {
    if (props.watch.reading(props.account.account_id)) return [];
    const reading = props.account.reading;
    const main = windows
      .map((name) => classWindow(reading, name))
      .filter((window) => window !== null);
    const headline = rowWindow(reading);
    return main.length > 0 ? main : headline ? [headline] : [];
  });
  const status = () =>
    props.watch.reading(props.account.account_id)
      ? usage.limits.reading
      : (readingText(props.account.reading)?.text ?? usage.limits.noWindow);
  return (
    <li class="ov-limit" data-account={props.account.account_id}>
      <span class="ov-limit-name" translate="no" title={props.account.label}>
        {props.account.label}
      </span>
      <Show
        when={readings().length > 0}
        fallback={<span class="ov-limit-text muted">{status()}</span>}
      >
        <div class="ov-limit-windows">
          <For each={readings()}>
            {(window) => <WindowRow window={window} />}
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
}) {
  const source = useContext(UsageSourceContext);
  const watch = source.watchLimits(() =>
    props.open ? { projectId: props.projectId, reads: "project" } : null,
  );
  const [all, setAll] = createSignal(false);
  const listId = createUniqueId();
  // ADE-201: the «stage» concept puts the account nearest a stop first and
  // draws its own rows; without the flag the card is as it was.
  const stage = activeConcept() === "stage";
  const accounts = () => {
    const list =
      watch.result()?.accounts.filter((account) => account.place !== "other") ??
      [];
    return stage ? worstFirst(list) : list;
  };
  const previewSize = () =>
    accounts().length > accountsShown ? accountsShown - 1 : accountsShown;
  const shown = () => (all() ? accounts() : accounts().slice(0, previewSize()));
  const hidden = () => accounts().length - shown().length;
  const href = () => usageHref("limits", { scope: props.projectId });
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
                {(account) =>
                  stage ? (
                    <StageAccountRow account={account()} watch={watch} />
                  ) : (
                    <AccountRow account={account()} watch={watch} />
                  )
                }
              </For>
              <Show when={!props.showAll && hidden() > 0}>
                <li class="ov-limit ov-limit-more muted">
                  {strings.overview.more(hidden())}
                </li>
              </Show>
            </ul>
            <Show when={props.showAll && accounts().length > previewSize()}>
              <div class="ov-limit-actions">
                <ShowAll
                  count={accounts().length}
                  controls={listId}
                  expanded={all()}
                  onToggle={() => setAll((value) => !value)}
                />
                <Show when={hidden() > 0}>
                  <span class="muted">{strings.overview.more(hidden())}</span>
                </Show>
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
