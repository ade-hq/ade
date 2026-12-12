// «Лимиты проекта»: the accounts the project draws on, in the window the
// switch picks (docs/contracts/usage.md 6.2). The arrow opens «Лимиты»
// for the project.
import { For, Show, createSignal, createUniqueId, useContext } from "solid-js";
import { ArrowRight } from "../shell/icons";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { usageHref } from "../usage/address";
import { classWindow, readingText, windowView } from "../usage/texts";
import {
  UsageSourceContext,
  type LimitsAccount,
  type LimitsWatch,
} from "../usage/usage-source";
import { Bar, Card, NoData, ShowAll, usageTone } from "./parts";

const text = strings.overview.limits;
const usage = strings.usage;

const windows = ["five_hour", "week"] as const;
type LimitWindow = (typeof windows)[number];

/** Rows the card has room for. */
const accountsShown = 3;

function AccountRow(props: {
  account: LimitsAccount;
  window: LimitWindow;
  watch: LimitsWatch;
}) {
  const view = () => {
    const current = classWindow(props.account.reading, props.window);
    return current ? windowView(current) : null;
  };
  /** What stands in the bar's place: never an empty bar. */
  const said = () => {
    if (props.watch.reading(props.account.account_id))
      return usage.limits.reading;
    const why = readingText(props.account.reading);
    if (why) return why.text;
    const current = view();
    return current
      ? usage.list([current.note, current.end].filter((part) => part !== null))
      : usage.limits.noWindow;
  };
  const percent = () =>
    props.watch.reading(props.account.account_id)
      ? null
      : (view()?.percent ?? null);
  return (
    <li class="ov-limit" data-account={props.account.account_id}>
      <span class="ov-limit-name" translate="no" title={props.account.label}>
        {props.account.label}
      </span>
      <Show
        when={percent() !== null}
        fallback={
          <span class="ov-limit-text muted" title={said()}>
            {said()}
          </span>
        }
      >
        <Bar value={percent() ?? 0} tone={usageTone(percent() ?? 0)} />
        <span class="ov-limit-value" title={said()}>
          {strings.percentOf(percent() ?? 0)}
        </span>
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
  const [window, setWindow] = createSignal<LimitWindow>("five_hour");
  const [all, setAll] = createSignal(false);
  const listId = createUniqueId();
  const accounts = () =>
    watch.result()?.accounts.filter((account) => account.place !== "other") ??
    [];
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
        <>
          <div class="ov-switch" role="group" aria-label={text.period}>
            <For each={windows}>
              {(name) => (
                <button
                  type="button"
                  aria-pressed={window() === name ? "true" : "false"}
                  onClick={() => setWindow(name)}
                >
                  {usage.limits.classes[name]}
                </button>
              )}
            </For>
          </div>
          <a
            class="icon-button"
            href={href()}
            aria-label={usage.card.allLimits}
            title={usage.card.allLimits}
            onClick={(event) => followInApp(event, href())}
          >
            <ArrowRight />
          </a>
        </>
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
                {(account) => (
                  <AccountRow
                    account={account()}
                    window={window()}
                    watch={watch}
                  />
                )}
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
