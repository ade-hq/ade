// «Лимиты проекта»: the accounts the project draws on and their limit windows
// (docs/contracts/usage.md 6.2). The arrow opens «Лимиты» for the project.
// ADE-206 brings in the card the owner chose in ADE-201: the account nearest
// a stop first, one row per account, a ring per window (limit-rings.ts).
import {
  For,
  Show,
  createMemo,
  createSignal,
  createUniqueId,
  useContext,
} from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import { ArrowRight } from "../shell/icons";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { usageHref } from "../usage/address";
import {
  readingText,
  windowName,
  windowView,
  type LimitWindow,
} from "../usage/texts";
import {
  UsageSourceContext,
  type LimitsAccount,
  type LimitsWatch,
} from "../usage/usage-source";
import { accountWindows, worstFirst } from "./limit-rings";
import { LimitRing } from "./LimitRing";
import { Card, NoData, ShowAll } from "./parts";

const text = strings.overview.limits;
const usage = strings.usage;

/** Rows the card has room for. */
const accountsShown = 3;

function WindowRing(props: {
  window: LimitWindow;
  among: readonly LimitWindow[];
}) {
  const view = createMemo(() => windowView(props.window));
  return (
    <LimitRing
      name={windowName(props.window, props.among)}
      percent={view().percent}
      reached={props.window.reached}
      resetsAt={
        props.window.ends_by === "reset" && props.window.state === "current"
          ? props.window.ends_at
          : null
      }
      note={view().note}
      end={view().end}
    />
  );
}

/** One account: its name on a line of its own, its windows side by side. */
function AccountRow(props: { account: LimitsAccount; watch: LimitsWatch }) {
  const readings = createMemo(() =>
    props.watch.reading(props.account.account_id)
      ? []
      : accountWindows(props.account.reading),
  );
  const status = () =>
    props.watch.reading(props.account.account_id)
      ? usage.limits.reading
      : (readingText(props.account.reading)?.text ?? usage.limits.noWindow);
  return (
    <li class="ov-limit" data-account={props.account.account_id}>
      <span class="ov-limit-who">
        <ClientMark client={props.account.client} />
        <span class="ov-limit-name" translate="no" title={props.account.label}>
          {props.account.label}
        </span>
      </span>
      <Show
        when={readings().length > 0}
        fallback={<span class="ov-limit-text muted">{status()}</span>}
      >
        <div class="ov-limit-windows">
          <For each={readings()}>
            {(window) => <WindowRing window={window} among={readings()} />}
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
  const accounts = createMemo(() =>
    worstFirst(
      watch.result()?.accounts.filter((account) => account.place !== "other") ??
        [],
    ),
  );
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
                {(account) => <AccountRow account={account()} watch={watch} />}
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
