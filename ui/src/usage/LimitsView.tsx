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
import { Bar, usageTone } from "../overview/parts";
import { followInApp, settingsHref } from "../shell/section-list";
import { language, strings } from "../strings";
import type { Common_AccountSpendCap } from "../ipc/wire.generated";
import {
  Answer,
  CutName,
  More,
  ScopeBar,
  StaleChip,
  WindowValue,
  createCuts,
  createTableWidth,
  firstRows,
  focusRow,
} from "./parts";
import type { UsagePlace } from "./address";
import { ReadTime } from "./ReadTime";
import { readBar } from "./refresh";
import {
  classWindow,
  clientName,
  hasLimitWindows,
  paceText,
  readingText,
  roomText,
  rowWindow,
  shareText,
  windowGroup,
  windowName,
  windowView,
} from "./texts";
import {
  UsageSourceContext,
  type LimitsAccount,
  type LimitsResult,
  type LimitsWatch,
} from "./usage-source";

const text = strings.usage.limits;

/** Projects a table's cell names, and the detail lists, before «ещё N». */
const cellProjects = 3;
const detailProjects = 5;

/** Characters of a label a phone's row shows beside a bar, or a reason. */
const labelRoom = { bar: 10, reason: 17 };
/** The same beside the chip of an outdated reading. */
const staleRoom = { bar: 8, reason: 13 };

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
function AccountStale(props: { account: LimitsAccount }) {
  return (
    <Show when={!props.account.home}>
      <StaleChip reading={props.account.reading} />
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

/** A refused folder is named instead: its last sign-in says nothing of it. */
function signedOut(account: LimitsAccount): boolean {
  return (
    account.home === undefined &&
    (account.sign_in === "signed_out" ||
      account.sign_in === "expired" ||
      (account.reading.state === "none" &&
        account.reading.why === "signed_out"))
  );
}

function showApiBudget(account: LimitsAccount): boolean {
  return (
    account.kind !== "subscription" &&
    account.home === undefined &&
    !signedOut(account)
  );
}

function limitStatus(account: LimitsAccount) {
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
  return readingText(reading, account.client);
}

function AccountObservations(props: { account: LimitsAccount }) {
  const labels = text.observations;
  const fields = () => {
    const account = props.account;
    const grant = account.api_grant;
    if (account.kind !== "subscription" && !grant) {
      return [{ label: labels.budget, value: labels.noData }];
    }
    if (account.home || signedOut(account)) return [];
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
    return "windows" in current && !props.account.home ? current : null;
  };
  const why = () =>
    signedOut(props.account) ? null : limitStatus(props.account);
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
                        muted={current().state === "stale"}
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
              <span>
                {current().no_new_data
                  ? text.noNewData(current().read_at)
                  : text.readAt(current().read_at)}
              </span>{" "}
              <AccountStale account={props.account} />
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
  open: boolean;
  onToggle: () => void;
}

type Cut = ReturnType<typeof createCuts>;

/** One line: mark, label, the headline window, then its end or the reason. */
function AccountLine(props: RowProps & { cut: Cut }) {
  const expandable = () => canExpand(props.account);
  const Control = dynamic(() => (expandable() ? "button" : "div"));
  const window = () => rowWindow(props.account.reading);
  const view = () => {
    const current = window();
    return current ? windowView(current) : null;
  };
  const busy = () => props.watch.reading(props.account.account_id);
  const valued = () =>
    !props.account.home && view()?.percent !== null && view();
  const refreshing = () =>
    busy() && !props.account.home && !hasLimitWindows(props.account.reading);
  const room = () =>
    (props.account.reading.state === "stale" ? staleRoom : labelRoom)[
      valued() ? "bar" : "reason"
    ];
  const said = () => {
    const current = view();
    const primary = window();
    if (primary?.name === "month" && !props.account.home)
      return windowName(primary);
    const status = limitStatus(props.account)?.text;
    if (status !== undefined) return status;
    const words = strings.usage.list(
      [
        primary?.model ? windowName(primary) : null,
        current?.note ?? null,
        current?.end ?? null,
      ].filter((part) => part !== null),
    );
    // The number is of these models alone.
    const group = primary && !primary.model && windowGroup(primary.name);
    return [group, words].filter(Boolean).join(" · ");
  };
  return (
    <li class="usage-item" data-account={props.account.account_id}>
      <Control
        type={expandable() ? "button" : undefined}
        tabindex={expandable() ? undefined : -1}
        class="usage-row usage-limit"
        data-usage-row
        data-state={props.account.reading.state}
        aria-expanded={
          expandable() ? (props.open ? "true" : "false") : undefined
        }
        onClick={expandable() ? props.onToggle : undefined}
      >
        <ClientMark client={props.account.client} />
        <span class="usage-name" translate="no" title={props.account.label}>
          <CutName
            name={props.account.label}
            cut={props.cut(props.account.label, room())}
          />
        </span>
        <span class="visually-hidden">{clientName(props.account.client)}</span>
        <Show when={valued()}>
          {(current) => (
            <span class="usage-limit-value">
              <Bar
                value={current().percent ?? 0}
                tone={usageTone(current().percent ?? 0)}
              />
              <span class="usage-percent">
                {strings.percentOf(current().percent ?? 0)}
              </span>
            </span>
          )}
        </Show>
        <Show
          when={refreshing() || said() || slowdowns(props.account).length > 0}
        >
          <span class="usage-limit-line">
            <Show when={refreshing() || said()}>
              <span class="usage-limit-text">
                {refreshing() ? text.reading : said()}
              </span>
            </Show>
            <SlowedChip account={props.account} />
          </span>
        </Show>
        <AccountStale account={props.account} />
      </Control>
      <AccountObservations account={props.account} />
      <Show when={!expandable() && grantUpdate(props.account)}>
        {(update) => <p class="muted usage-grant-update">{update()}</p>}
      </Show>
      <Show when={needsQwenConsole(props.account)}>
        <QwenConsoleAction account={props.account} hint />
      </Show>
      <Show when={expandable() && props.open}>
        <AccountDetail account={props.account} watch={props.watch} />
      </Show>
    </li>
  );
}

function AccountLines(props: {
  accounts: readonly LimitsAccount[];
  watch: LimitsWatch;
  cut: Cut;
  open: string | null;
  onToggle: (id: string) => void;
}) {
  return (
    <For each={props.accounts} keyed={(account) => account.account_id}>
      {(account) => (
        <AccountLine
          account={account()}
          watch={props.watch}
          cut={props.cut}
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
  watch: LimitsWatch;
  open: string | null;
  onToggle: (id: string) => void;
}) {
  const [all, setAll] = createSignal(false);
  const [others, setOthers] = createSignal(false);
  let list: HTMLDivElement | undefined;
  const own = createMemo(() => {
    const accounts = props.accounts.filter(
      (account) => account.place !== "other",
    );
    return props.scoped
      ? accounts
      : groupsOf(accounts, false).flatMap((group) => group.accounts);
  });
  const rest = () =>
    props.accounts.filter((account) => account.place === "other");
  const cut = createCuts(() => props.accounts.map((account) => account.label));
  const shown = () => (all() ? own() : own().slice(0, firstRows));
  const hidden = () => own().length - shown().length;
  return (
    <div class="usage-list" ref={(element) => (list = element)}>
      <Show when={props.scoped && own().length === 0}>
        <p class="muted">{text.noneInProject}</p>
      </Show>
      <For each={groupsOf(shown(), props.scoped)} keyed={(group) => group.id}>
        {(group) => (
          <>
            <Show when={group().title}>
              {(title) => <h3 class="usage-group-line">{title()}</h3>}
            </Show>
            <ul aria-label={group().title ?? text.listLabel}>
              <AccountLines
                accounts={group().accounts}
                watch={props.watch}
                cut={cut}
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
            cut={cut}
            open={props.open}
            onToggle={props.onToggle}
          />
        </ul>
      </Show>
    </div>
  );
}

function AccountCells(
  props: RowProps & {
    showOther: boolean;
    showProjects: boolean;
  },
) {
  const expandable = () => canExpand(props.account);
  const Control = dynamic(() => (expandable() ? "button" : "div"));
  const reading = () => props.account.reading;
  const status = () => limitStatus(props.account);
  const refreshing = () =>
    props.watch.reading(props.account.account_id) &&
    !props.account.home &&
    !hasLimitWindows(reading());
  // A table's cell has room for both sentences of this reason.
  const rest = () => {
    const current = reading();
    return current.state === "none" && current.why === "opencode_no_windows"
      ? status()?.detail
      : null;
  };
  const budgetInWindowCells = () =>
    showApiBudget(props.account) && reading().state === "none" && !status();
  const windowColumns = () => (props.showOther ? 3 : 2);
  const cell = (kind: "five_hour" | "week" | "other") => {
    const window = () => classWindow(reading(), kind);
    return (
      <Show
        when={window()}
        fallback={
          <span class="muted" aria-label={text.noWindow}>
            {"\u2014"}
          </span>
        }
      >
        {(current) => (
          <div class="usage-window-cell">
            <Show
              when={
                kind === "other" || current().model
                  ? windowName(current())
                  : windowGroup(current().name)
              }
            >
              {(name) => <span>{name()}</span>}
            </Show>
            <WindowValue
              window={current()}
              muted={reading().state === "stale"}
            />
          </div>
        )}
      </Show>
    );
  };
  const projects = () => props.account.projects;
  return (
    <>
      <tr
        class="usage-line"
        data-account={props.account.account_id}
        data-state={reading().state}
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
          <Control
            type={expandable() ? "button" : undefined}
            tabindex={expandable() ? undefined : -1}
            class="usage-open"
            data-usage-row
            aria-expanded={
              expandable() ? (props.open ? "true" : "false") : undefined
            }
            title={props.account.label}
            onClick={expandable() ? props.onToggle : undefined}
          >
            <ClientMark client={props.account.client} />
            <span class="usage-name" translate="no">
              {props.account.label}
            </span>
            <span class="visually-hidden">
              {clientName(props.account.client)}
            </span>
          </Control>
          <SlowedChip account={props.account} />
          <Show when={!budgetInWindowCells()}>
            <AccountObservations account={props.account} />
          </Show>
          <Show when={!status() && needsQwenConsole(props.account)}>
            <QwenConsoleAction account={props.account} hint />
          </Show>
        </th>
        <Show
          when={status()}
          fallback={
            <Show
              when={budgetInWindowCells()}
              fallback={
                <>
                  <td>{cell("five_hour")}</td>
                  <td>{cell("week")}</td>
                  <Show when={props.showOther}>
                    <td>{cell("other")}</td>
                  </Show>
                </>
              }
            >
              <td colspan={windowColumns()} class="usage-api-budget">
                <AccountObservations account={props.account} />
              </td>
            </Show>
          }
        >
          {(said) => (
            <td colspan={windowColumns()} class="muted">
              {said().text}
              <Show when={rest()}>{(more) => <> {more()}</>}</Show>
              <Show when={needsQwenConsole(props.account)}>
                <QwenConsoleAction account={props.account} hint />
              </Show>
            </td>
          )}
        </Show>
        <td>
          <Show when={!refreshing()} fallback={text.reading}>
            <Show
              when={!expandable() && grantUpdate(props.account)}
              fallback={<ReadTime account={props.account} />}
              keyed
            >
              {(update) => update}
            </Show>{" "}
            <AccountStale account={props.account} />
          </Show>
        </td>
        <Show when={props.showProjects}>
          <td>
            {strings.usage.list([
              ...projects()
                .slice(0, cellProjects)
                .map((project) => project.name),
              ...(projects().length > cellProjects
                ? [strings.overview.more(projects().length - cellProjects)]
                : []),
            ])}
          </td>
        </Show>
      </tr>
      <Show when={expandable() && props.open}>
        <tr class="usage-detail-line">
          <td colspan={2 + windowColumns() + Number(props.showProjects)}>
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
  accounts: readonly LimitsAccount[];
}

/** By client for all projects; a project's own accounts, then the others. */
function groupsOf(
  accounts: readonly LimitsAccount[],
  scoped: boolean,
): Group[] {
  if (scoped) {
    const own = accounts.filter((account) => account.place !== "other");
    const others = accounts.filter((account) => account.place === "other");
    return [
      { id: "own", title: null, accounts: own },
      { id: "others", title: text.othersTitle, accounts: others },
    ].filter((group) => group.accounts.length > 0);
  }
  const byClient = new Map<LimitsAccount["client"], LimitsAccount[]>();
  for (const account of accounts) {
    const group = byClient.get(account.client);
    if (group) group.push(account);
    else byClient.set(account.client, [account]);
  }
  return Array.from(byClient, ([client, accounts]) => ({
    id: client,
    title: clientName(client),
    accounts,
  }));
}

function AccountTable(props: {
  accounts: readonly LimitsAccount[];
  scoped: boolean;
  watch: LimitsWatch;
  open: string | null;
  onToggle: (id: string) => void;
}) {
  const groups = createMemo(() => groupsOf(props.accounts, props.scoped));
  const showOther = createMemo(() =>
    props.accounts.some((account) => classWindow(account.reading, "other")),
  );
  const showProjects = createMemo(() =>
    props.accounts.some((account) => account.projects.length > 0),
  );
  const columns = () => 4 + Number(showOther()) + Number(showProjects());
  return (
    <table class="usage-table usage-limits-table" aria-label={text.listLabel}>
      <thead>
        <tr>
          <th scope="col" data-column="account">
            {text.columns.account}
          </th>
          <th scope="col">{text.classes.five_hour}</th>
          <th scope="col">{text.classes.week}</th>
          <Show when={showOther()}>
            <th scope="col">{text.columns.other}</th>
          </Show>
          <th scope="col" data-column="read">
            {text.columns.read}
          </th>
          <Show when={showProjects()}>
            <th scope="col" data-column="projects">
              {text.columns.projects}
            </th>
          </Show>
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
                  <th colspan={columns()} scope="rowgroup">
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
                  showOther={showOther()}
                  showProjects={showProjects()}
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
}) {
  const source = useContext(UsageSourceContext);
  const wide = createTableWidth();
  const watch = source.watchLimits(() => ({
    projectId: props.place.scope,
    reads: "all",
  }));
  const [open, setOpen] = createSignal<string | null>(null);
  const toggle = (id: string) =>
    setOpen((current) => (current === id ? null : id));
  const list = (result: LimitsResult) => ({
    accounts: result.accounts,
    scoped: props.place.scope !== null,
    watch,
    open: open(),
    onToggle: toggle,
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
          {(name) => <ScopeBar section="limits" name={name()} />}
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
            <Show when={wide()} fallback={<AccountList {...list(result())} />}>
              <AccountTable {...list(result())} />
            </Show>
          </Show>
        )}
      </Answer>
    </div>
  );
}
