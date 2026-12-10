// «Лимиты проекта»: use of each account the project's agents run on, in the
// window the switch picks. Three rows at most; a longer list ends in «ещё N».
import { For, Show, createSignal } from "solid-js";
import { strings } from "../strings";
import type { LimitAccount } from "./overview-source";
import { Bar, Card, NoData, usageTone } from "./parts";

const text = strings.overview.limits;

export type LimitWindow = "fiveHour" | "week" | "month";
const windows: readonly LimitWindow[] = ["fiveHour", "week", "month"];

/** Rows the card has room for. */
const accountsShown = 3;

function AccountRow(props: { account: LimitAccount; window: LimitWindow }) {
  const value = () => props.account[props.window];
  return (
    <li class="ov-limit">
      <span class="ov-limit-name" translate="no" title={props.account.name}>
        {props.account.name}
      </span>
      <Show
        when={value() !== null}
        fallback={
          <>
            <Bar value={0} />
            <span class="ov-limit-value muted">{strings.overview.noData}</span>
          </>
        }
      >
        <Bar value={value() ?? 0} tone={usageTone(value() ?? 0)} />
        <span class="ov-limit-value">
          <Show
            when={(value() ?? 0) >= 100 && props.account.reset}
            fallback={strings.overview.percent(value() ?? 0)}
          >
            {(reset) => text.reset(reset())}
          </Show>
        </span>
      </Show>
    </li>
  );
}

export function LimitsCard(props: {
  accounts: readonly LimitAccount[];
  /** «Лимиты проекта» unless named otherwise, as under the roster. */
  title?: string;
}) {
  const [window, setWindow] = createSignal<LimitWindow>("fiveHour");
  const known = () =>
    props.accounts.some((account) => account[window()] !== null);
  // A list longer than the card gives its last row to «ещё N».
  const rows = () =>
    props.accounts.length > accountsShown
      ? props.accounts.slice(0, accountsShown - 1)
      : props.accounts;
  const hidden = () => props.accounts.length - rows().length;
  return (
    <Card
      area="limits"
      title={props.title ?? text.title}
      head={
        <div class="ov-switch" role="group" aria-label={text.period}>
          <For each={windows}>
            {(name) => (
              <button
                type="button"
                aria-pressed={window() === name ? "true" : "false"}
                onClick={() => setWindow(name)}
              >
                {text.periods[name]}
              </button>
            )}
          </For>
        </div>
      }
    >
      <Show
        when={props.accounts.length > 0}
        fallback={<NoData title={text.none} text={text.noneText} />}
      >
        <Show when={known()} fallback={<NoData text={text.noMonth} />}>
          <ul class="ov-limit-list">
            <For each={rows()}>
              {(account) => <AccountRow account={account} window={window()} />}
            </For>
            <Show when={hidden() > 0}>
              <li class="ov-limit ov-limit-more muted">
                {strings.overview.more(hidden())}
              </li>
            </Show>
          </ul>
        </Show>
      </Show>
    </Card>
  );
}
