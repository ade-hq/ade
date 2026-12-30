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
import type { JSX } from "@solidjs/web";
import { currencyDigits } from "../accounts/spend-amount";
import { ChevronDown, ChevronRight } from "../shell/icons";
import { followInApp } from "../shell/section-list";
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
import { Forecast } from "./Forecast";
import {
  accountAvailability,
  isModelLimit,
  isSummaryWindow,
  limitPeriods,
  limitReasons,
  shownWindows,
  type AccountAvailability,
} from "./limit-row";
import {
  AccountNow,
  AvailabilitySummary,
  LimitPeriodCell,
  accountHref,
} from "./LimitRowParts";
import { LimitWindowValue } from "./LimitWindowValue";
import { visibleLimitReason } from "./renewal-copy";
import { needsSignIn, readBar } from "./refresh";
import {
  clientName,
  paceText,
  projectShareText,
  readingText,
  roomText,
  shareText,
  windowName,
  type LimitWindow,
} from "./texts";
import {
  UsageSourceContext,
  type LimitsAccount,
  type LimitsResult,
  type LimitsWatch,
} from "./usage-source";

import "./limits-page.css";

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
  const why = () => {
    const { reading, qwen_console_why } = props.account;
    return (
      qwen_console_why ??
      (reading.state === "none" && reading.why.startsWith("qwen_console_")
        ? reading.why
        : undefined)
    );
  };
  const hint = () => {
    if (!desktop) return text.qwenPhone;
    return why() === "qwen_console_unavailable"
      ? text.qwenRetry
      : text.qwenHint;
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
      <Show when={why()}>{(reason) => <span>{text.why[reason()]}</span>}</Show>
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

function observationFields(account: LimitsAccount) {
  const labels = text.observations;
  if (needsSignIn(account)) return [];
  const grant = account.api_grant;
  if (account.home) return [];
  if (showApiBudget(account) && grant) {
    return [
      { label: labels.remaining, value: usd(grant.remaining_usd) },
      { label: labels.spent, value: usd(grant.spent_usd) },
      {
        label: labels.grantExpiry,
        value: grant.expires_at ? observationTime(grant.expires_at) : undefined,
      },
      { label: labels.spendPace, value: usd(grant.spend_usd_per_day) },
    ].filter((field) => field.value !== undefined);
  }
  const credits = account.codex_credits;
  const resets = account.codex_reset_grants;
  const resetExpiry = resets?.available_count
    ? resets.earliest_reported_expires_at
    : undefined;
  return [
    {
      label: labels.codexCredits,
      value: credits?.unlimited
        ? labels.unlimited
        : creditBalance(credits?.balance),
    },
    {
      label: labels.fullResets,
      value: positiveDecimal(resets?.available_count),
    },
    {
      label: labels.resetExpiry,
      value: resetExpiry ? observationTime(resetExpiry) : undefined,
    },
  ].filter((field) => field.value !== undefined);
}

function AccountObservations(props: { account: LimitsAccount }) {
  const fields = () => observationFields(props.account);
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

function positiveDecimal(value: number | undefined): string | undefined {
  return value !== undefined && value > 0 ? decimal(value) : undefined;
}

function creditBalance(value: number | undefined): string | undefined {
  return value !== undefined && value > 0 && value < 0.005
    ? `< ${decimal(0.01)}`
    : positiveDecimal(value);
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

function AccountDetail(props: {
  account: LimitsAccount;
  watch: LimitsWatch;
  windows: readonly LimitWindow[];
  availability: AccountAvailability;
  spend: Common_UsageMatrixAmount | "pending" | undefined;
}) {
  const [allProjects, setAllProjects] = createSignal(false);
  let projects: HTMLUListElement | undefined;
  const reading = () => props.account.reading;
  const legacy = () => !props.watch.result()?.visible_refresh;
  const why = () => {
    const account = props.account;
    const current = reading();
    if (account.home) return limitStatus(account);
    if (props.availability.signIn || "windows" in current) return null;
    if (legacy()) return limitStatus(account);
    if (account.renewal?.state === "failed") return null;
    if (current.state === "empty")
      return current.source === "open_code2_console"
        ? { text: text.openCode.awaitingLimits, detail: null }
        : null;
    // Automatic read failures are announced by AccountNow after the core's delay.
    switch (current.why) {
      case "no_reading":
        return account.client === "open_code2" || !account.renewal
          ? limitStatus(account, true)
          : null;
      case "quota_only":
      case "probe_blocked":
      case "probe_not_eligible":
      case "claude_platform_unsupported":
      case "claude_version_unsupported":
      case "claude_plan_unsupported":
      case "claude_model_call":
      case "claude_capture_incomplete":
      case "opencode_no_windows":
        return limitStatus(account, true);
      default:
        return null;
    }
  };
  const source = () => {
    const current = reading();
    if (!props.windows.length || !("windows" in current)) return undefined;
    const label = text.sources[current.source];
    return label === clientName(props.account.client) ? undefined : label;
  };
  const models = () => props.windows.filter(isModelLimit);
  const inSummary = (window: LimitWindow) =>
    props.account.kind !== "api_key" && isSummaryWindow(window);
  const otherWindows = () =>
    props.windows.filter(
      (window) => !inSummary(window) && !isModelLimit(window),
    );
  const summaryDetails = () =>
    props.windows.filter(
      (window) =>
        inSummary(window) &&
        (Boolean(window.forecast) || roomText(window, props.account)),
    );
  const qwen = () => {
    const current = reading();
    return "windows" in current && current.source === "qwen_console";
  };
  const readsManually = () =>
    legacy() &&
    !qwen() &&
    !needsQwenConsole(props.account) &&
    !(showApiBudget(props.account) && readBar(props.account));
  const hasDetails = () =>
    why() ||
    source() ||
    props.account.ceiling ||
    props.account.projects.length ||
    models().length ||
    otherWindows().length ||
    summaryDetails().length ||
    limitReasons(props.account).length ||
    observationFields(props.account).length ||
    props.spend ||
    qwen() ||
    readsManually() ||
    incompleteReading(props.account) ||
    props.windows.length;
  const shown = () =>
    allProjects()
      ? props.account.projects
      : props.account.projects.slice(0, detailProjects);
  const hidden = () => props.account.projects.length - shown().length;
  const href = () => accountHref(props.account);
  const hasCap = () =>
    props.account.projects.some((project) => project.spend_cap);
  const hasShareLimit = () =>
    props.account.projects.some(
      ({ share }) => share && share.limit_percent !== null,
    );
  return (
    <div class="usage-detail usage-account-detail">
      <p class="usage-detail-name visually-hidden" translate="no">
        {props.account.label}
      </p>
      <Show when={!hasDetails()}>
        <p class="muted">{text.screen.noDetails}</p>
      </Show>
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
          <a href={href()} onClick={(event) => followInApp(event, href())}>
            {text.openAccount}
          </a>
        </p>
      </Show>
      <Show when={source()}>
        {(label) => <p class="muted">{text.source(label())}</p>}
      </Show>
      <Show when={summaryDetails().length}>
        <WindowDetails
          heading={text.screen.forecast}
          windows={summaryDetails()}
          account={props.account}
          availability={props.availability}
          showValues={false}
          allWindows={props.windows}
        />
      </Show>
      <Show when={otherWindows().length}>
        <WindowDetails
          heading={text.columns.other}
          windows={otherWindows()}
          account={props.account}
          availability={props.availability}
          showValues
          allWindows={props.windows}
        />
      </Show>
      <Show when={models().length}>
        <WindowDetails
          heading={text.screen.models}
          windows={models()}
          account={props.account}
          availability={props.availability}
          showValues
          allWindows={props.windows}
        />
      </Show>
      <Show when={limitReasons(props.account).length}>
        <ul class="usage-slowdowns">
          <For each={limitReasons(props.account)}>
            {(reason) => (
              <li data-slowdown={reason.reason}>
                {paceText(reason, props.windows)}
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={incompleteReading(props.account)}>
        <p class="muted">{text.incomplete}</p>
      </Show>
      <AccountObservations account={props.account} />
      <Show when={props.spend}>
        <div class="usage-account-spend">
          <h3>{text.periodSpend}</h3>
          <Show
            when={props.spend !== "pending" && props.spend}
            fallback={
              <span class="muted" role="status">
                {strings.usage.loading}
              </span>
            }
          >
            {(amount) => (
              <>
                <strong>
                  {strings.overview.spend.tokens(amount().counted_tokens)}
                </strong>
                <span class="muted" data-account-price>
                  {periodPrice(amount())}
                </span>
              </>
            )}
          </Show>
        </div>
      </Show>
      <Show when={props.account.ceiling}>
        {(ceiling) => (
          <p data-basis={ceiling().basis}>
            {shareText("ceiling", ceiling(), props.account)}
          </p>
        )}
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
                      projectShareText(project.share, props.account)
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
      <Show when={props.windows.length}>
        <p class="muted usage-note">{text.note}</p>
      </Show>
      <Show when={qwen()}>
        <QwenConsoleAction account={props.account} />
      </Show>
      <Show when={readsManually()}>
        <LegacyRead account={props.account} watch={props.watch} />
      </Show>
    </div>
  );
}

/** The older core still uses its manual read in the opened row. */
function LegacyRead(props: { account: LimitsAccount; watch: LimitsWatch }) {
  const [pressedRead, setPressedRead] = createSignal(false);
  const busy = () => props.watch.reading(props.account.account_id);
  const manualRead = () => busy() && pressedRead();
  const bar = () => readBar(props.account);
  const descriptionId = () => `limits-read-${props.account.account_id}`;
  createEffect(busy, (reading) => {
    if (!reading) setPressedRead(false);
  });
  return (
    <>
      <Show when={props.watch.readFailed(props.account.account_id)}>
        <p role="alert">{text.readFailed}</p>
      </Show>
      <div class="usage-read">
        <button
          type="button"
          class="ov-button"
          aria-label={
            manualRead() ? text.reading : text.readLabel(props.account.label)
          }
          aria-describedby={bar() ? descriptionId() : undefined}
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
            <span class="muted" id={descriptionId()}>
              {text.readBar[why()]}
            </span>
          )}
        </Show>
      </div>
    </>
  );
}

function incompleteReading(account: LimitsAccount): boolean {
  const { reading } = account;
  return "completeness" in reading && reading.completeness === "incomplete";
}

function WindowDetails(props: {
  heading: string;
  windows: readonly LimitWindow[];
  allWindows: readonly LimitWindow[];
  account: LimitsAccount;
  availability: AccountAvailability;
  showValues: boolean;
}) {
  return (
    <section class="limits-detail-section">
      <h3>{props.heading}</h3>
      <ul class="usage-windows">
        <For each={props.windows} keyed={(window) => window.name}>
          {(window) => {
            const unavailable = () =>
              isModelLimit(window()) && props.availability.blocked;
            const paced = () =>
              limitReasons(props.account).some(
                (reason) =>
                  reason.reason === "weekly_pace" &&
                  reason.window === window().name,
              );
            return (
              <li data-window={window().name}>
                <span class="usage-window-name">
                  {windowName(window(), props.allWindows)}
                </span>
                <Show
                  when={!unavailable()}
                  fallback={
                    <span class="muted">
                      {props.availability.until
                        ? text.screen.modelUnavailableUntil(
                            strings.usage.moment(props.availability.until),
                          )
                        : text.screen.modelUnavailable}
                    </span>
                  }
                >
                  <div>
                    <Show when={props.showValues}>
                      <LimitWindowValue
                        window={window()}
                        muted={
                          props.availability.blocked &&
                          !props.availability.windowsStopped.has(window().name)
                        }
                      />
                    </Show>
                    <Show when={roomText(window(), props.account)}>
                      {(room) => (
                        <span class="usage-window-room" data-room>
                          {room()}
                        </span>
                      )}
                    </Show>
                    <Show when={!paced() && window().forecast}>
                      {(forecast) => (
                        <Forecast
                          forecast={forecast()}
                          resetsAt={window().resets_at}
                          noEstimateText={text.screen.noData}
                        />
                      )}
                    </Show>
                  </div>
                </Show>
              </li>
            );
          }}
        </For>
      </ul>
    </section>
  );
}

type AccountLedger = ReadonlyMap<string, Common_UsageMatrixAmount> | "pending";
type ResetAction = (account: LimitsAccount) => JSX.Element;

interface RowProps {
  account: LimitsAccount;
  watch: LimitsWatch;
  ledger: AccountLedger | undefined;
  asOf: string;
  resetAction?: ResetAction;
  open: boolean;
  onToggle: () => void;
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

function AccountIdentity(props: { account: LimitsAccount }) {
  return (
    <div class="limits-identity">
      <span class="usage-name" title={props.account.label} translate="no">
        {props.account.label}
      </span>
      <span class="limits-client">{clientName(props.account.client)}</span>
    </div>
  );
}

function AccountDisclosure(props: RowProps) {
  return (
    <button
      type="button"
      class="limits-disclosure"
      data-usage-row
      aria-label={props.account.label}
      aria-expanded={props.open ? "true" : "false"}
      onClick={props.onToggle}
    >
      <ChevronDown />
    </button>
  );
}

function AccountRowContent(props: RowProps & { wide?: boolean }) {
  const windows = createMemo(() => shownWindows(props.account));
  const availability = createMemo(() => accountAvailability(props.account));
  props.watch.showAccounts?.(() => [props.account.account_id]);
  const now = () => (
    <div class="limits-account-now">
      <AccountNow
        account={props.account}
        availability={availability()}
        windows={windows()}
        asOf={props.asOf}
      />
      <Show when={needsQwenConsole(props.account)}>
        <QwenConsoleAction account={props.account} hint />
      </Show>
      <Show when={props.resetAction}>
        {(action) => action()(props.account)}
      </Show>
    </div>
  );
  const period = (value: (typeof limitPeriods)[number]) => (
    <LimitPeriodCell
      account={props.account}
      availability={availability()}
      windows={windows()}
      period={value}
      showLabel={!props.wide}
    />
  );
  const detail = () => (
    <AccountDetail
      account={props.account}
      watch={props.watch}
      windows={windows()}
      availability={availability()}
      spend={
        props.ledger === "pending"
          ? "pending"
          : props.ledger?.get(props.account.account_id)
      }
    />
  );
  const disclosure = () => <AccountDisclosure {...props} />;
  return props.wide ? (
    <>
      <tr
        class="usage-line"
        data-account={props.account.account_id}
        data-state={props.account.reading.state}
        data-expandable
        data-open={props.open ? "" : undefined}
        onClick={(event) => {
          if (!(
            event.target instanceof Element && event.target.closest("button, a")
          ))
            props.onToggle();
        }}
      >
        <th scope="row">
          <AccountIdentity account={props.account} />
        </th>
        <td>{now()}</td>
        <td>{period("week")}</td>
        <td>{period("five_hour")}</td>
        <td class="limits-disclosure-cell">{disclosure()}</td>
      </tr>
      <Show when={props.open}>
        <tr class="usage-detail-line">
          <td colspan="5">{detail()}</td>
        </tr>
      </Show>
    </>
  ) : (
    <li
      class="usage-item usage-account-summary"
      data-account={props.account.account_id}
      data-open={props.open ? "" : undefined}
    >
      <div class="limits-mobile-row">
        <AccountIdentity account={props.account} />
        {disclosure()}
        {now()}
        {period("week")}
        {period("five_hour")}
      </div>
      <Show when={props.open}>{detail()}</Show>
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
        <AccountRowContent
          account={account()}
          asOf={props.asOf}
          resetAction={props.resetAction}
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
  asOf: string;
  resetAction?: ResetAction;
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
      <ul aria-label={text.listLabel}>
        <AccountLines
          accounts={shown()}
          asOf={props.asOf}
          resetAction={props.resetAction}
          watch={props.watch}
          ledger={props.ledger}
          open={props.open}
          onToggle={props.onToggle}
        />
      </ul>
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
            asOf={props.asOf}
            resetAction={props.resetAction}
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

interface Group {
  id: string;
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
  asOf: string;
  resetAction?: ResetAction;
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
          <th scope="col">{text.screen.now}</th>
          <For each={limitPeriods}>
            {(period) => <th scope="col">{text.screen[period]}</th>}
          </For>
          <td aria-hidden="true" class="limits-disclosure-cell" />
        </tr>
      </thead>
      <For each={groups()} keyed={(group) => group.id}>
        {(group) => (
          <tbody>
            <Show when={group().other}>
              <tr class="usage-group-line">
                <th colspan="5" scope="rowgroup">
                  {text.othersTitle}
                </th>
              </tr>
            </Show>
            <For
              each={group().accounts}
              keyed={(account) => account.account_id}
            >
              {(account) => (
                <AccountRowContent
                  wide
                  account={account()}
                  asOf={props.asOf}
                  resetAction={props.resetAction}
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
  /** An account action, supplied by the reset feature when available. */
  resetAction?: ResetAction;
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
    if (spend.problem()) return undefined;
    const result = spend.result();
    if (!result) return spend.pending() ? "pending" : undefined;
    const matrix = result.matrix;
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
    asOf: result.as_of,
    resetAction: props.resetAction,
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
        <Show when={props.scopeName}>
          {(name) => (
            <ScopeBar section="limits" name={name()} place={props.place} />
          )}
        </Show>
      </div>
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
            <AvailabilitySummary
              accounts={
                props.place.scope === null
                  ? result().accounts
                  : result().accounts.filter(({ place }) => place !== "other")
              }
            />
            <Show when={wide()} fallback={<AccountList {...list(result())} />}>
              <AccountTable {...list(result())} />
            </Show>
          </Show>
        )}
      </Answer>
      <div class="usage-period-ledger">
        <h3 class="usage-summary-title">{strings.usage.matrix.title}</h3>
        <SpendPeriods
          place={props.place}
          months={months()}
          onChange={props.onChange}
        />
        <p class="muted">{text.countedThroughAde}</p>
        <Show when={props.place.month}>
          <p class="muted">{text.currentWithMonth}</p>
        </Show>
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
