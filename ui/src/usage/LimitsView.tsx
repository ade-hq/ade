// «Лимиты»: every account's windows as its vendor reports them
// (docs/contracts/usage.md 2 and 6.2). One line per account on a phone, five
// before «Ещё N»; a table on a wide window. A row opens in place, one at a
// time, with every window, where the reading came from, the ceiling and the
// projects that draw on the account.
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  onSettled,
  useContext,
} from "solid-js";
import { dynamic } from "@solidjs/web";
import { accountSettingsId } from "../accounts/AccountPlanStatus";
import { currencyDigits } from "../accounts/spend-amount";
import { ClientMark } from "../clients/ClientMark";
import { ChevronRight } from "../shell/icons";
import { followInApp, settingsHref } from "../shell/section-list";
import { language, strings } from "../strings";
import type {
  Common_AccountSpendCap,
  Common_UsageMatrixAmount,
} from "../ipc/wire.generated";
import {
  Answer,
  Coverage,
  More,
  ScopeBar,
  StaleChip,
  WindowValue,
  createTableWidth,
  firstRows,
  focusRow,
} from "./parts";
import { calendarMonths, usageHref, type UsagePlace } from "./address";
import { LocalUsage } from "./LocalUsage";
import {
  SpendMatrix,
  accountOrderRank,
  type AccountOrder,
} from "./SpendMatrix";
import { SpendPeriods } from "./SpendPeriods";
import { MonthCoverage } from "./SpendView";
import { limitRenewalLine, visibleLimitReason } from "./renewal-copy";
import { ReadTime } from "./ReadTime";
import { needsSignIn, readBar } from "./refresh";
import {
  clientName,
  hasLimitWindows,
  paceText,
  readingText,
  roomText,
  shareText,
  windowName,
} from "./texts";
import {
  UsageSourceContext,
  type LimitsAccount,
  type LimitsResult,
  type LimitsWatch,
} from "./usage-source";

const text = strings.usage.limits;

const detailProjects = 5;

function needsQwenConsole(account: LimitsAccount): boolean {
  return (
    account.home === undefined &&
    (account.qwen_console_why !== undefined ||
      (account.reading.state === "none" &&
        account.reading.why.startsWith("qwen_console_")))
  );
}

function QwenConsoleAction(props: { account: LimitsAccount; hint?: boolean }) {
  const desktop = isTauri();
  const [opening, setOpening] = createSignal(false);
  const [problem, setProblem] = createSignal<string>();
  const hint = () => {
    if (!desktop) return text.qwenPhone;
    const { reading, qwen_console_why } = props.account;
    const why =
      qwen_console_why ?? (reading.state === "none" ? reading.why : undefined);
    return why === "qwen_console_unavailable" ? text.qwenRetry : text.qwenHint;
  };
  async function open() {
    setOpening(true);
    setProblem(undefined);
    try {
      await invoke("open_qwen_console", {
        accountId: props.account.account_id,
        title: text.qwenTitle(props.account.label),
      });
    } catch (error) {
      setProblem(
        error === "qwen_requires_macos_14" ? text.qwenMac : text.qwenOpenFailed,
      );
    } finally {
      setOpening(false);
    }
  }
  return (
    <div class="usage-qwen">
      <Show when={props.account.qwen_console_why}>
        {(why) => <span>{text.why[why()]}</span>}
      </Show>
      <Show when={props.hint}>
        <span class="muted">{hint()}</span>
      </Show>
      <span class="muted">{text.qwenBackground}</span>
      <Show when={desktop}>
        <button
          type="button"
          class="ov-button"
          disabled={opening()}
          onClick={open}
        >
          {text.qwenOpen}
        </button>
        <Show when={problem()}>
          <span role="alert">{problem()}</span>
        </Show>
      </Show>
    </div>
  );
}

/** A refused folder is named in place of its numbers, so nothing there is old. */
function AccountStale(props: { account: LimitsAccount; watch: LimitsWatch }) {
  const href = () =>
    `${settingsHref("accounts")}#${accountSettingsId(props.account.account_id)}`;
  return (
    <Show when={!props.account.home}>
      <Show
        when={props.watch.result()?.visible_refresh}
        fallback={<StaleChip reading={props.account.reading} />}
      >
        <Show when={limitRenewalLine(props.account)}>
          {(line) => <span role="status">{line()}</span>}
        </Show>
        <Show
          when={
            props.account.renewal?.state === "failed" &&
            (props.account.renewal.why === "signed_out" ||
              props.account.renewal.why === "claude_auth_unverified")
          }
        >
          <a href={href()} onClick={(event) => followInApp(event, href())}>
            {strings.accounts.signInButton}
          </a>
        </Show>
      </Show>
    </Show>
  );
}

/** Why the account is slowed down now; nothing from a core without the pace. */
const slowdowns = (account: LimitsAccount) => account.pace?.reasons ?? [];

function SlowedChip(props: { account: LimitsAccount }) {
  return (
    <Show when={slowdowns(props.account).length > 0}>
      <span class="usage-chip" data-slowed>
        {text.pace.slowed}
      </span>
    </Show>
  );
}

function showApiBudget(account: LimitsAccount): boolean {
  return (
    account.kind !== "subscription" &&
    account.home === undefined &&
    !needsSignIn(account)
  );
}

function limitStatus(account: LimitsAccount, visibleRefresh?: boolean) {
  const { reading } = account;
  if (account.home) return { text: text.home[account.home], detail: null };
  if (
    showApiBudget(account) &&
    reading.state === "none" &&
    (reading.why === "probe_not_eligible" ||
      // OpenCode says when its numbers come, whoever pays.
      (reading.why === "no_reading" && account.client !== "open_code2") ||
      reading.why === "claude_platform_unsupported")
  )
    return null;
  const result = readingText(reading, account.client);
  if (
    visibleRefresh &&
    "why" in reading &&
    reading.why &&
    reading.why !== "no_reading"
  ) {
    return {
      text: visibleLimitReason(reading.why),
      detail: result?.detail ?? null,
    };
  }
  return result;
}

function AccountObservations(props: { account: LimitsAccount }) {
  const labels = text.observations;
  const fields = () => {
    const account = props.account;
    if (needsSignIn(account)) return [];
    const grant = account.api_grant;
    if (account.kind !== "subscription" && !grant) {
      return [{ label: labels.budget, value: labels.noData }];
    }
    if (account.home) return [];
    if (showApiBudget(account) && grant) {
      return [
        { label: labels.remaining, value: usd(grant.remaining_usd) },
        { label: labels.spent, value: usd(grant.spent_usd) },
        {
          label: labels.grantExpiry,
          value: grant.expires_at
            ? observationTime(grant.expires_at)
            : undefined,
        },
        { label: labels.spendPace, value: usd(grant.spend_usd_per_day) },
      ].filter((field) => field.value !== undefined);
    }
    const credits = account.codex_credits;
    const resets = account.codex_reset_grants;
    const resetExpiry = resets?.earliest_reported_expires_at;
    return [
      {
        label: labels.codexCredits,
        value: credits?.unlimited
          ? labels.unlimited
          : creditBalance(credits?.balance),
      },
      { label: labels.fullResets, value: decimal(resets?.available_count) },
      {
        label: labels.resetExpiry,
        value: resetExpiry ? observationTime(resetExpiry) : undefined,
      },
    ].filter((field) => field.value !== undefined);
  };
  return (
    <Show when={fields().length}>
      <dl class="usage-observations">
        <For each={fields()}>
          {(field) => (
            <div class="usage-observation">
              <dt>{field.label}</dt>
              <dd>{field.value}</dd>
            </div>
          )}
        </For>
      </dl>
    </Show>
  );
}

function decimal(value: number | undefined): string | undefined {
  return value === undefined
    ? undefined
    : new Intl.NumberFormat(language(), { maximumFractionDigits: 2 }).format(
        value,
      );
}

function creditBalance(value: number | undefined): string | undefined {
  return value !== undefined && value > 0 && value < 0.005
    ? `< ${decimal(0.01)}`
    : decimal(value);
}

function usd(value: number | undefined): string | undefined {
  return value === undefined
    ? undefined
    : new Intl.NumberFormat(language(), {
        style: "currency",
        currency: "USD",
      }).format(value);
}

function observationTime(value: string): string {
  const date = new Date(value);
  if (date.getFullYear() === new Date().getFullYear()) {
    return strings.usage.moment(value);
  }
  return new Intl.DateTimeFormat(language(), {
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  }).format(date);
}

function grantUpdate(account: LimitsAccount): string | undefined {
  const grant = account.api_grant;
  return showApiBudget(account) && grant
    ? text.observations.recorded(observationTime(grant.observed_at))
    : undefined;
}

function canExpand(account: LimitsAccount): boolean {
  const { reading } = account;
  return (
    account.kind === "subscription" ||
    ("windows" in reading && reading.windows.length > 0) ||
    // The second sentence of this reason is in the opened row on a phone.
    (reading.state === "none" && reading.why === "opencode_no_windows") ||
    account.projects.length > 0
  );
}

export function budgetText(cap: Common_AccountSpendCap): string {
  const digits = currencyDigits(cap.currency);
  const format = new Intl.NumberFormat(language(), {
    style: "currency",
    currency: cap.currency,
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
  const amount = BigInt(cap.amount_minor);
  const scale = 10n ** BigInt(digits);
  const minor = (amount % scale).toString().padStart(digits, "0");
  const price = format
    .formatToParts(amount / scale)
    .map((part) => (part.type === "fraction" ? minor : part.value))
    .join("");
  return text.budget.cap(price, text.budget.period[cap.period]);
}

function AccountDetail(props: { account: LimitsAccount; watch: LimitsWatch }) {
  const [allProjects, setAllProjects] = createSignal(false);
  const [pressedRead, setPressedRead] = createSignal(false);
  let projects: HTMLUListElement | undefined;
  const reading = () => props.account.reading;
  // The last numbers belong to the former folder, so a refused one shows none.
  const windows = () => {
    const current = reading();
    return "windows" in current &&
      !props.account.home &&
      !needsSignIn(props.account)
      ? current
      : null;
  };
  const why = () =>
    needsSignIn(props.account)
      ? null
      : limitStatus(props.account, props.watch.result()?.visible_refresh);
  const shown = () =>
    allProjects()
      ? props.account.projects
      : props.account.projects.slice(0, detailProjects);
  const hidden = () => props.account.projects.length - shown().length;
  const busy = () => props.watch.reading(props.account.account_id);
  const manualRead = () => busy() && pressedRead();
  createEffect(busy, (reading) => {
    if (!reading) setPressedRead(false);
  });
  const bar = () => readBar(props.account);
  const accountHref = () =>
    `${settingsHref("accounts")}#${accountSettingsId(props.account.account_id)}`;
  const qwen = () => windows()?.source === "qwen_console";
  const metered = () =>
    props.account.metered ?? props.account.kind !== "subscription";
  const hasCap = () =>
    props.account.projects.some((project) => project.spend_cap);
  const hasShareLimit = () =>
    props.account.projects.some(
      ({ share }) => share && share.limit_percent !== null,
    );
  return (
    <div class="usage-detail usage-account-detail">
      <p class="usage-detail-name" translate="no">
        {props.account.label}
      </p>
      <Show when={why()}>
        {(said) => (
          <div>
            <p>{said().text}</p>
            <Show when={said().detail}>
              {(detail) => <p class="muted">{detail()}</p>}
            </Show>
          </div>
        )}
      </Show>
      <Show when={props.account.home}>
        <p>
          <a
            href={accountHref()}
            onClick={(event) => followInApp(event, accountHref())}
          >
            {text.openAccount}
          </a>
        </p>
      </Show>
      <Show when={windows()}>
        {(current) => (
          <>
            <ul class="usage-windows">
              <For each={current().windows} keyed={(window) => window.name}>
                {(window) => (
                  <li data-window={window().name}>
                    <span
                      class="usage-window-name"
                      data-scoped={
                        window().name.startsWith("seven_day_scoped.")
                          ? ""
                          : undefined
                      }
                      title={window().model}
                    >
                      {windowName(window(), current().windows)}
                    </span>
                    <div>
                      <WindowValue
                        window={window()}
                        muted={
                          !props.watch.result()?.visible_refresh &&
                          current().state === "stale"
                        }
                        detail
                        paced={slowdowns(props.account).some(
                          ({ reason, window: name }) =>
                            reason === "weekly_pace" && name === window().name,
                        )}
                        room={roomText(window(), props.account)}
                      />
                    </div>
                  </li>
                )}
              </For>
            </ul>
            <Show when={slowdowns(props.account).length > 0}>
              <ul class="usage-slowdowns">
                <For each={slowdowns(props.account)}>
                  {(reason) => (
                    <li data-slowdown={reason.reason}>
                      {paceText(reason, current().windows)}
                    </li>
                  )}
                </For>
              </ul>
            </Show>
            <p class="usage-facts">
              <span>{text.source(text.sources[current().source])}</span>{" "}
              <Show when={!props.watch.result()?.visible_refresh}>
                <span>
                  {current().no_new_data
                    ? text.noNewData(current().read_at)
                    : text.readAt(current().read_at)}
                </span>{" "}
              </Show>
              <Show when={!props.watch.result()?.visible_refresh}>
                <AccountStale account={props.account} watch={props.watch} />
              </Show>
            </p>
            <Show when={current().completeness === "incomplete"}>
              <p class="muted">{text.incomplete}</p>
            </Show>
          </>
        )}
      </Show>
      <Show when={grantUpdate(props.account)}>
        {(update) => <p class="muted">{update()}</p>}
      </Show>
      <Show when={props.account.ceiling}>
        {(ceiling) => (
          <p data-basis={ceiling().basis}>
            {shareText("ceiling", ceiling(), props.account)}
          </p>
        )}
      </Show>
      <Show when={metered() && props.account.kind === "subscription"}>
        <div class="usage-budget">
          <Show
            when={hasCap()}
            fallback={
              <p class="muted">{text.budget.balanceAndCycleUnavailable}</p>
            }
          >
            <dl>
              <div>
                <dt>{text.budget.balance}</dt>
                <dd class="muted">{text.budget.unavailable}</dd>
              </div>
              <div>
                <dt>{text.budget.cycle}</dt>
                <dd class="muted">{text.budget.unavailable}</dd>
              </div>
            </dl>
          </Show>
          <Show when={!hasCap()}>
            <p class="muted">{text.budget.noCaps}</p>
          </Show>
        </div>
      </Show>
      <Show when={props.account.projects.length > 0}>
        <div class="usage-projects">
          <h3>{text.columns.projects}</h3>
          <ul ref={(element) => (projects = element)}>
            <For each={shown()}>
              {(project) => (
                <li data-usage-row tabindex="-1">
                  <span class="usage-project-name" title={project.name}>
                    {project.name}
                  </span>
                  <span class="muted">
                    {strings.usage.list(
                      project.relations.map(
                        (relation) => text.relations[relation],
                      ),
                    )}
                  </span>
                  <Show
                    when={
                      project.share &&
                      shareText("share", project.share, props.account)
                    }
                  >
                    {(said) => (
                      <span data-basis={project.share?.basis}>{said()}</span>
                    )}
                  </Show>
                  <Show when={project.spend_cap}>
                    {(cap) => <span data-spend-cap>{budgetText(cap())}</span>}
                  </Show>
                </li>
              )}
            </For>
          </ul>
          <Show when={hidden() > 0}>
            <More
              name="projects"
              label={text.moreProjects(hidden())}
              onOpen={() => {
                setAllProjects(true);
                onSettled(() => focusRow(projects, detailProjects));
              }}
            />
          </Show>
          <Show when={hasShareLimit()}>
            <p class="muted usage-note">{text.shareNote}</p>
          </Show>
        </div>
      </Show>
      <Show when={hasCap()}>
        <p class="muted">{text.budget.informational}</p>
      </Show>
      <Show when={props.account.kind === "subscription" || hasCap()}>
        <p class="muted usage-note">{text.note}</p>
      </Show>
      <Show when={props.watch.readFailed(props.account.account_id)}>
        <p role="alert">{text.readFailed}</p>
      </Show>
      <Show when={qwen()}>
        <QwenConsoleAction account={props.account} />
      </Show>
      <Show
        when={
          !props.watch.result()?.visible_refresh &&
          !qwen() &&
          !needsQwenConsole(props.account) &&
          !(showApiBudget(props.account) && bar())
        }
      >
        <div class="usage-read">
          <button
            type="button"
            class="ov-button"
            aria-label={
              manualRead() ? text.reading : text.readLabel(props.account.label)
            }
            aria-describedby={bar() ? "usage-read-bar" : undefined}
            aria-disabled={busy() ? "true" : undefined}
            aria-busy={manualRead() ? "true" : undefined}
            disabled={bar() !== null}
            onClick={() => {
              if (busy()) return;
              props.watch.read(props.account.account_id);
              setPressedRead(true);
            }}
          >
            <span class="usage-read-label" aria-hidden="true">
              <span data-inactive={manualRead() ? "" : undefined}>
                {text.read}
              </span>
              <span data-inactive={manualRead() ? undefined : ""}>
                {text.reading}
              </span>
            </span>
          </button>
          <span class="visually-hidden" role="status">
            {manualRead() ? text.reading : ""}
          </span>
          <Show when={bar()}>
            {(why) => (
              <span class="muted" id="usage-read-bar">
                {text.readBar[why()]}
              </span>
            )}
          </Show>
        </div>
      </Show>
    </div>
  );
}

interface RowProps {
  account: LimitsAccount;
  watch: LimitsWatch;
  ledger: AccountLedger | undefined;
  open: boolean;
  onToggle: () => void;
}

type AccountLedger = ReadonlyMap<string, Common_UsageMatrixAmount>;

function AccountSpend(props: {
  id: string;
  ledger: AccountLedger | undefined;
}) {
  const amount = () => props.ledger?.get(props.id);
  return (
    <div class="usage-account-spend">
      <Show when={props.ledger} fallback={<span aria-hidden="true">—</span>}>
        <Show
          when={amount()}
          fallback={<span class="muted">{text.noRecordedSpend}</span>}
        >
          {(spent) => (
            <>
              <strong>
                {strings.overview.spend.tokens(spent().counted_tokens)}
              </strong>
              <span class="muted" data-account-price>
                {periodPrice(spent())}
              </span>
            </>
          )}
        </Show>
      </Show>
    </div>
  );
}

function periodPrice(spent: Common_UsageMatrixAmount): string {
  const labels = strings.usage.spend;
  const value = spent.equivalent;
  if (value.state === "none") return labels.unpriced;
  const amount = strings.moneyShort(value.amount_micros);
  return value.state === "partial" || value.lower_bound
    ? labels.pricedFrom(amount)
    : labels.priced(amount);
}

/** The summary and detail read the same windows, keyed by their wire names. */
function AccountLimits(
  props: Pick<RowProps, "account" | "watch" | "open"> & {
    showStatusDetail?: boolean;
  },
) {
  const reading = () => props.account.reading;
  const signedOut = () => needsSignIn(props.account);
  const incomplete = () => {
    const current = reading();
    return "completeness" in current && current.completeness === "incomplete";
  };
  const status = () => {
    if (signedOut())
      return readingText(
        { state: "none", why: "signed_out" },
        props.account.client,
      );
    const current = reading();
    if (
      !props.open &&
      current.state === "none" &&
      current.why === "agy_no_windows" &&
      canExpand(props.account) &&
      readBar(props.account) === null
    )
      return {
        text: props.watch.result()?.visible_refresh
          ? visibleLimitReason("agy_no_windows")
          : text.agyOpenForRefresh,
        detail: null,
      };
    return limitStatus(props.account, props.watch.result()?.visible_refresh);
  };
  const statusDetail = () => {
    const current = reading();
    return props.showStatusDetail &&
      current.state === "none" &&
      current.why === "opencode_no_windows"
      ? status()?.detail
      : null;
  };
  const windows = () => {
    const current = reading();
    return signedOut() || props.account.home || !("windows" in current)
      ? []
      : current.windows;
  };
  const refreshing = () =>
    props.watch.reading(props.account.account_id) &&
    !props.account.home &&
    !hasLimitWindows(reading());
  const href = () =>
    settingsHref("accounts") +
    "#" +
    accountSettingsId(props.account.account_id);
  return (
    <div class="usage-account-limits">
      <Show when={status()}>
        {(said) => (
          <p class="usage-limit-text" data-account-status>
            {refreshing() ? text.reading : said().text}
            <Show when={statusDetail()}>{(detail) => <> {detail()}</>}</Show>
          </p>
        )}
      </Show>
      <Show
        when={signedOut()}
        fallback={
          <>
            <Show when={!props.open && windows().length > 0}>
              <ul class="usage-summary-windows">
                <For each={windows()} keyed={(window) => window.name}>
                  {(window) => (
                    <li class="usage-window-cell" data-window={window().name}>
                      <span class="usage-window-name">
                        {windowName(window(), windows())}
                      </span>
                      <WindowValue
                        window={window()}
                        muted={
                          !props.watch.result()?.visible_refresh &&
                          reading().state === "stale"
                        }
                        summary
                      />
                    </li>
                  )}
                </For>
              </ul>
            </Show>
            <Show when={needsQwenConsole(props.account)}>
              <QwenConsoleAction account={props.account} hint />
            </Show>
            <div class="usage-account-notes muted">
              <AccountStale account={props.account} watch={props.watch} />
              <Show when={props.watch.readFailed(props.account.account_id)}>
                <span>{text.readFailed}</span>
              </Show>
              <Show when={incomplete()}>
                <span>{text.incomplete}</span>
              </Show>
              <Show
                when={
                  !props.watch.result()?.visible_refresh &&
                  !props.open &&
                  windows().length > 0
                }
              >
                <span class="usage-summary-read">
                  <ReadTime account={props.account} format={text.readAt} />
                </span>
              </Show>
            </div>
          </>
        }
      >
        <a
          class="ov-button"
          href={href()}
          onClick={(event) => followInApp(event, href())}
        >
          {strings.accounts.signInButton}
        </a>
      </Show>
    </div>
  );
}

function AccountIdentity(props: Omit<RowProps, "ledger" | "watch">) {
  const expandable = () => canExpand(props.account);
  const Control = dynamic(() => (expandable() ? "button" : "div"));
  return (
    <Control
      type={expandable() ? "button" : undefined}
      tabindex={expandable() ? undefined : -1}
      class="usage-open"
      data-usage-row
      aria-expanded={expandable() ? (props.open ? "true" : "false") : undefined}
      title={props.account.label}
      onClick={expandable() ? props.onToggle : undefined}
    >
      <ClientMark client={props.account.client} />
      <span class="usage-name" translate="no">
        {props.account.label}
      </span>
      <span class="visually-hidden">{clientName(props.account.client)}</span>
    </Control>
  );
}

function AccountLine(props: RowProps) {
  props.watch.showAccounts?.(() => [props.account.account_id]);
  return (
    <li
      class="usage-item usage-account-summary"
      data-account={props.account.account_id}
    >
      <div class="usage-account-identity">
        <AccountIdentity
          account={props.account}
          open={props.open}
          onToggle={props.onToggle}
        />
        <SlowedChip account={props.account} />
      </div>
      <AccountSpend id={props.account.account_id} ledger={props.ledger} />
      <AccountLimits
        account={props.account}
        watch={props.watch}
        open={props.open}
      />
      <AccountObservations account={props.account} />
      <Show when={!canExpand(props.account) && grantUpdate(props.account)}>
        {(update) => <p class="muted usage-grant-update">{update()}</p>}
      </Show>
      <Show when={canExpand(props.account) && props.open}>
        <AccountDetail account={props.account} watch={props.watch} />
      </Show>
    </li>
  );
}

function AccountLines(
  props: Omit<RowProps, "account" | "open" | "onToggle"> & {
    accounts: readonly LimitsAccount[];
    open: string | null;
    onToggle: (id: string) => void;
  },
) {
  return (
    <For each={props.accounts} keyed={(account) => account.account_id}>
      {(account) => (
        <AccountLine
          account={account()}
          ledger={props.ledger}
          watch={props.watch}
          open={props.open === account().account_id}
          onToggle={() => props.onToggle(account().account_id)}
        />
      )}
    </For>
  );
}

function AccountList(props: {
  accounts: readonly LimitsAccount[];
  scoped: boolean;
  order: AccountOrder;
  ledger: AccountLedger | undefined;
  watch: LimitsWatch;
  open: string | null;
  onToggle: (id: string) => void;
}) {
  const [all, setAll] = createSignal(false);
  const [others, setOthers] = createSignal(false);
  let list: HTMLDivElement | undefined;
  const groups = createMemo(() =>
    groupsOf(props.accounts, props.scoped, props.order),
  );
  const own = () =>
    groups()
      .filter((group) => !group.other)
      .flatMap((group) => group.accounts);
  const rest = () =>
    groups()
      .filter((group) => group.other)
      .flatMap((group) => group.accounts);
  const shown = () =>
    all() || own().length <= 8 ? own() : own().slice(0, firstRows);
  const hidden = () => own().length - shown().length;
  return (
    <div class="usage-list" ref={(element) => (list = element)}>
      <Show when={props.scoped && own().length === 0}>
        <p class="muted">{text.noneInProject}</p>
      </Show>
      <For
        each={groupsOf(shown(), props.scoped, props.order)}
        keyed={(group) => group.id}
      >
        {(group) => (
          <>
            <Show when={group().title}>
              {(title) => <h3 class="usage-group-line">{title()}</h3>}
            </Show>
            <ul aria-label={group().title ?? text.listLabel}>
              <AccountLines
                accounts={group().accounts}
                watch={props.watch}
                ledger={props.ledger}
                open={props.open}
                onToggle={props.onToggle}
              />
            </ul>
          </>
        )}
      </For>
      <Show when={hidden() > 0}>
        <More
          name="accounts"
          label={
            props.scoped ? text.moreInProject(hidden()) : text.more(hidden())
          }
          onOpen={() => {
            setAll(true);
            onSettled(() => focusRow(list, firstRows));
          }}
        />
      </Show>
      <Show when={rest().length > 0 && !others()}>
        <More
          name="others"
          label={text.others(rest().length)}
          onOpen={() => {
            const before = shown().length;
            setOthers(true);
            onSettled(() => focusRow(list, before));
          }}
        />
      </Show>
      <Show when={others() && rest().length > 0}>
        <h3 class="usage-group">{text.othersTitle}</h3>
        <ul aria-label={text.othersTitle}>
          <AccountLines
            accounts={rest()}
            watch={props.watch}
            ledger={props.ledger}
            open={props.open}
            onToggle={props.onToggle}
          />
        </ul>
      </Show>
    </div>
  );
}

function AccountCells(props: RowProps) {
  props.watch.showAccounts?.(() => [props.account.account_id]);
  const expandable = () => canExpand(props.account);
  return (
    <>
      <tr
        class="usage-line"
        data-account={props.account.account_id}
        data-state={props.account.reading.state}
        data-expandable={expandable() ? "" : undefined}
        data-open={expandable() && props.open ? "" : undefined}
        onClick={(event) => {
          const target = event.target;
          if (
            !expandable() ||
            (target instanceof Element && target.closest("button, a"))
          )
            return;
          props.onToggle();
        }}
      >
        <th scope="row">
          <AccountIdentity
            account={props.account}
            open={props.open}
            onToggle={props.onToggle}
          />
          <SlowedChip account={props.account} />
          <AccountObservations account={props.account} />
          <Show when={!expandable() && grantUpdate(props.account)}>
            {(update) => <p class="muted usage-grant-update">{update()}</p>}
          </Show>
        </th>
        <td>
          <AccountSpend id={props.account.account_id} ledger={props.ledger} />
        </td>
        <td>
          <AccountLimits
            account={props.account}
            watch={props.watch}
            open={props.open}
            showStatusDetail
          />
        </td>
      </tr>
      <Show when={expandable() && props.open}>
        <tr class="usage-detail-line">
          <td colspan="3">
            <AccountDetail account={props.account} watch={props.watch} />
          </td>
        </tr>
      </Show>
    </>
  );
}

interface Group {
  id: string;
  title: string | null;
  rank: number;
  other: boolean;
  accounts: LimitsAccount[];
}

/** By client for all projects; a project's own accounts, then the others. */
function groupsOf(
  accounts: readonly LimitsAccount[],
  scoped: boolean,
  order: AccountOrder,
): Group[] {
  const groups = new Map<string, Group>();
  const ordered =
    scoped && order === "api"
      ? [...accounts].sort(
          (a, b) =>
            accountOrderRank(order, a.kind) - accountOrderRank(order, b.kind),
        )
      : accounts;
  for (const account of ordered) {
    const rank = scoped ? 0 : accountOrderRank(order, account.kind);
    const place = scoped
      ? account.place === "other"
        ? "others"
        : "own"
      : account.client;
    const id = rank + ":" + place;
    let group = groups.get(id);
    if (!group) {
      group = {
        id,
        rank,
        accounts: [],
        other: scoped && place === "others",
        title: scoped
          ? place === "others"
            ? text.othersTitle
            : null
          : clientName(account.client),
      };
      groups.set(id, group);
    }
    group.accounts.push(account);
  }
  return [...groups.values()].sort(
    (a, b) => Number(a.other) - Number(b.other) || a.rank - b.rank,
  );
}

function AccountTable(props: {
  accounts: readonly LimitsAccount[];
  scoped: boolean;
  order: AccountOrder;
  ledger: AccountLedger | undefined;
  watch: LimitsWatch;
  open: string | null;
  onToggle: (id: string) => void;
}) {
  const groups = createMemo(() =>
    groupsOf(props.accounts, props.scoped, props.order),
  );
  return (
    <table class="usage-table usage-limits-table" aria-label={text.listLabel}>
      <thead>
        <tr>
          <th scope="col" data-column="account">
            {text.columns.account}
          </th>
          <th scope="col" data-column="spend">
            {text.periodSpend}
          </th>
          <th scope="col">{text.liveForecast}</th>
        </tr>
      </thead>
      <For each={groups()} keyed={(group) => group.id}>
        {(group) => (
          <tbody>
            {/* ADE-183: a section label, not a row: no mark, so a client's
                group does not read as one of its accounts. */}
            <Show when={group().title}>
              {(title) => (
                <tr class="usage-group-line">
                  <th colspan="3" scope="rowgroup">
                    {title()}
                  </th>
                </tr>
              )}
            </Show>
            <For
              each={group().accounts}
              keyed={(account) => account.account_id}
            >
              {(account) => (
                <AccountCells
                  account={account()}
                  ledger={props.ledger}
                  watch={props.watch}
                  open={props.open === account().account_id}
                  onToggle={() => props.onToggle(account().account_id)}
                />
              )}
            </For>
          </tbody>
        )}
      </For>
    </table>
  );
}

export function LimitsView(props: {
  title: string;
  place: UsagePlace;
  /** The scope's project name; null outside a scope. */
  scopeName: string | null;
  onChange: (next: Partial<UsagePlace>) => void;
}) {
  const source = useContext(UsageSourceContext);
  const wide = createTableWidth();
  const watch = source.watchLimits(() => ({
    projectId: props.place.scope,
    reads: "all",
  }));
  const spend = source.watchSpend(() => ({
    period: props.place.month ?? props.place.period,
    by: "project",
    matrix: true,
    limit: 1000,
    ...(props.place.scope === null
      ? {}
      : { filter: { project_id: props.place.scope } }),
  }));
  const [months, setMonths] = createSignal<readonly string[]>([]);
  createEffect(spend.result, (result) => {
    if (result)
      setMonths(
        result.calendar?.months ?? calendarMonths(Date.parse(result.as_of)),
      );
  });
  const ledger = createMemo<AccountLedger | undefined>(() => {
    const matrix = spend.problem() ? undefined : spend.result()?.matrix;
    if (!matrix) return undefined;
    const amounts = new Map<string, Common_UsageMatrixAmount>();
    for (const column of matrix.columns) {
      if (column.key.kind === "account") amounts.set(column.key.id, column);
    }
    return amounts;
  });
  const [order, setOrder] = createSignal<AccountOrder>("client");
  const accountIds = createMemo(() =>
    groupsOf(
      watch.result()?.accounts ?? [],
      props.place.scope !== null,
      order(),
    ).flatMap(({ accounts }) => accounts.map(({ account_id }) => account_id)),
  );
  const [open, setOpen] = createSignal<string | null>(null);
  const toggle = (id: string) =>
    setOpen((current) => (current === id ? null : id));
  const list = (result: LimitsResult) => ({
    accounts: result.accounts,
    scoped: props.place.scope !== null,
    ledger: ledger(),
    order: order(),
    watch,
    open: open(),
    onToggle: toggle,
  });
  const detailsHref = () =>
    usageHref("limits", {
      ...props.place,
      by: props.place.scope === null ? "project" : "role",
    });
  return (
    <div class="usage" data-usage="limits">
      <div class="usage-head">
        <h2 id="section-title" tabindex="-1">
          {props.title}
        </h2>
        <Show when={!watch.problem() && watch.result()}>
          {(result) => (
            <span class="muted usage-updated">
              {text.updated(result().as_of)}
            </span>
          )}
        </Show>
        <Show when={props.scopeName}>
          {(name) => (
            <ScopeBar section="limits" name={name()} place={props.place} />
          )}
        </Show>
      </div>
      <SpendPeriods
        place={props.place}
        months={months()}
        onChange={props.onChange}
      />
      <p class="muted usage-spend-scope-note">{text.countedThroughAde}</p>
      <Show when={props.place.month}>
        <p class="muted">{text.currentWithMonth}</p>
      </Show>
      <h3 class="usage-summary-title usage-accounts-heading">
        {text.accountsTitle}
      </h3>
      <Answer watch={watch}>
        {(result) => (
          <Show
            when={result().accounts.length > 0}
            fallback={
              <p class="section-empty">
                <span class="section-empty-title">{text.none}</span>
                <span>{text.noneText}</span>
              </p>
            }
          >
            <Show when={wide()} fallback={<AccountList {...list(result())} />}>
              <AccountTable {...list(result())} />
            </Show>
          </Show>
        )}
      </Answer>
      <div class="usage-period-ledger">
        <h3 class="usage-summary-title">{strings.usage.matrix.title}</h3>
        <Answer watch={spend}>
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
                  <Show
                    when={matrix().columns.length > 0}
                    fallback={
                      <Show when={!result().local?.length}>
                        <p class="muted">{strings.usage.spend.empty}</p>
                      </Show>
                    }
                  >
                    <SpendMatrix
                      matrix={matrix()}
                      result={result()}
                      accountIds={accountIds()}
                      order={order()}
                      onOrder={setOrder}
                    />
                    <Show
                      when={matrix().columns.some(
                        ({ key }) => key.kind !== "account" || key.removed,
                      )}
                    >
                      <p class="muted">{text.matrixTotalsNote}</p>
                    </Show>
                  </Show>
                )}
              </Show>
              <LocalUsage rows={result().local} />
              <Coverage coverage={result().coverage} wide={wide()} />
            </>
          )}
        </Answer>
      </div>
      <a
        class="ov-link usage-spend-details"
        href={detailsHref()}
        onClick={(event) => followInApp(event, detailsHref())}
      >
        {text.spendDetails}
        <ChevronRight />
      </a>
    </div>
  );
}
