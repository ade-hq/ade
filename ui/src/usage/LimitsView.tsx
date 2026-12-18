// «Лимиты»: every account's windows as its vendor reports them
// (docs/contracts/usage.md 2 and 6.2). One line per account on a phone, five
// before «Ещё N»; a table on a wide window. A row opens in place, one at a
// time, with every window, where the reading came from, the ceiling and the
// projects that draw on the account.
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  For,
  Show,
  createMemo,
  createSignal,
  onSettled,
  useContext,
} from "solid-js";
import { ClientMark } from "../clients/ClientMark";
import { Bar, usageTone } from "../overview/parts";
import { language, strings } from "../strings";
import type { Common_AccountSpendCap } from "../ipc/wire.generated";
import {
  Answer,
  CutName,
  More,
  ScopeBar,
  WindowValue,
  createCuts,
  createTableWidth,
  firstRows,
  focusRow,
} from "./parts";
import type { UsagePlace } from "./address";
import { readBar } from "./refresh";
import {
  classWindow,
  clientName,
  readingText,
  rowWindow,
  shareText,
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
    account.qwen_console_why !== undefined ||
    (account.reading.state === "none" &&
      account.reading.why.startsWith("qwen_console_"))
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

function StaleChip(props: { account: LimitsAccount }) {
  return (
    <Show when={props.account.reading.state === "stale"}>
      <span class="usage-chip">{text.stale}</span>
    </Show>
  );
}

function Observation(props: { label: string; value?: string }) {
  return (
    <div class="usage-observation">
      <dt>{props.label}</dt>
      <dd title={props.value}>{props.value ?? text.observations.noData}</dd>
    </div>
  );
}

function AccountObservations(props: {
  account: LimitsAccount;
  detail?: boolean;
}) {
  const labels = text.observations;
  const codex = () =>
    props.account.client === "codex" && props.account.kind === "subscription";
  const api = () => props.account.kind !== "subscription";
  const claude = () =>
    props.account.client === "claude_code" &&
    props.account.kind === "subscription";
  const scoped = () => {
    const reading = props.account.reading;
    return "windows" in reading
      ? reading.windows.filter((window) =>
          window.name.startsWith("seven_day_scoped."),
        )
      : [];
  };
  const credits = () => {
    const report = props.account.codex_credits;
    return report?.unlimited ? labels.unlimited : decimal(report?.balance);
  };
  const grant = () => props.account.api_grant;
  const pace = () => {
    const value = grant()?.spend_usd_per_day;
    return value === undefined
      ? undefined
      : labels.perDay(
          new Intl.NumberFormat(language(), {
            style: "currency",
            currency: "USD",
            currencyDisplay: "code",
            maximumSignificantDigits: 6,
          }).format(value),
        );
  };
  const showModels = () => claude() && (!props.detail || scoped().length === 0);
  return (
    <Show when={codex() || api() || showModels()}>
      <dl class="usage-observations">
        <Show when={codex()}>
          <Observation label={labels.codexCredits} value={credits()} />
          <Observation
            label={labels.fullResets}
            value={decimal(props.account.codex_reset_grants?.available_count)}
          />
          <Observation
            label={labels.resetExpiry}
            value={observationTime(
              props.account.codex_reset_grants?.earliest_reported_expires_at,
            )}
          />
        </Show>
        <Show when={api()}>
          <Observation
            label={labels.grantExpiry}
            value={observationTime(grant()?.expires_at)}
          />
          <Observation label={labels.spendPace} value={pace()} />
          <Show when={props.detail && grant()}>
            {(report) => (
              <Observation
                label={labels.recorded}
                value={observationTime(report().observed_at)}
              />
            )}
          </Show>
        </Show>
        <Show when={showModels()}>
          <For each={scoped()} fallback={<Observation label={labels.model} />}>
            {(window) => (
              <Observation label={labels.model} value={window.model} />
            )}
          </For>
        </Show>
      </dl>
    </Show>
  );
}

function decimal(value: number | undefined): string | undefined {
  return value === undefined
    ? undefined
    : new Intl.NumberFormat(language(), {
        maximumSignificantDigits: 12,
      }).format(value);
}

function observationTime(value: string | undefined): string | undefined {
  return value
    ? new Intl.DateTimeFormat(language(), {
        dateStyle: "medium",
        timeStyle: "short",
      }).format(new Date(value))
    : undefined;
}

function budgetText(cap: Common_AccountSpendCap): string {
  const format = new Intl.NumberFormat(language(), {
    style: "currency",
    currency: cap.currency,
  });
  const digits = format.resolvedOptions().maximumFractionDigits ?? 0;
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
  let projects: HTMLUListElement | undefined;
  const reading = () => props.account.reading;
  const windows = () => {
    const current = reading();
    return "windows" in current ? current : null;
  };
  const why = () => readingText(reading());
  const shown = () =>
    allProjects()
      ? props.account.projects
      : props.account.projects.slice(0, detailProjects);
  const hidden = () => props.account.projects.length - shown().length;
  const busy = () => props.watch.reading(props.account.account_id);
  const bar = () => readBar(props.account);
  const qwen = () => windows()?.source === "qwen_console";
  const metered = () =>
    props.account.metered ?? props.account.kind !== "subscription";
  const hasCap = () =>
    props.account.projects.some((project) => project.spend_cap);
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
      <Show when={windows()}>
        {(current) => (
          <>
            <ul class="usage-windows">
              <For each={current().windows}>
                {(window) => (
                  <li data-window={window.name}>
                    <span
                      class="usage-window-name"
                      data-scoped={
                        window.name.startsWith("seven_day_scoped.")
                          ? ""
                          : undefined
                      }
                      title={window.model}
                    >
                      {window.name.startsWith("seven_day_scoped.")
                        ? window.model
                          ? `${text.classes.week} (${window.model})`
                          : `${windowName(window, current().windows)} · ${text.observations.noData}`
                        : windowName(window, current().windows)}
                    </span>
                    <div>
                      <WindowValue
                        window={window}
                        muted={current().state === "stale"}
                        detail
                      />
                    </div>
                  </li>
                )}
              </For>
            </ul>
            <p class="usage-facts">
              <span>{text.source(text.sources[current().source])}</span>{" "}
              <span>{text.readAt(current().read_at)}</span>{" "}
              <StaleChip account={props.account} />
            </p>
            <Show when={current().completeness === "incomplete"}>
              <p class="muted">{text.incomplete}</p>
            </Show>
          </>
        )}
      </Show>
      <AccountObservations account={props.account} detail />
      <Show when={props.account.ceiling}>
        {(ceiling) => (
          <p data-basis={ceiling().basis}>
            {shareText("ceiling", ceiling(), props.account)}
          </p>
        )}
      </Show>
      <Show when={metered()}>
        <div class="usage-budget">
          <Show
            when={props.account.kind !== "subscription" || hasCap()}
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
                  <Show when={project.share}>
                    {(share) => (
                      <span data-basis={share().basis}>
                        {shareText("share", share(), props.account)}
                      </span>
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
        </div>
      </Show>
      <Show when={hasCap()}>
        <p class="muted">{text.budget.informational}</p>
      </Show>
      <p class="muted usage-note">{text.note}</p>
      <Show when={props.watch.readFailed(props.account.account_id)}>
        <p role="alert">{text.readFailed}</p>
      </Show>
      <Show when={qwen()}>
        <QwenConsoleAction account={props.account} />
      </Show>
      <Show when={!qwen() && !needsQwenConsole(props.account)}>
        <div class="usage-read">
          <button
            type="button"
            class="ov-button"
            aria-label={
              busy() ? undefined : text.readLabel(props.account.label)
            }
            aria-describedby={bar() ? "usage-read-bar" : undefined}
            aria-disabled={busy() ? "true" : undefined}
            disabled={bar() !== null}
            onClick={() => {
              if (!busy()) props.watch.read(props.account.account_id);
            }}
          >
            {busy() ? text.reading : text.read}
          </button>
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
  const window = () => rowWindow(props.account.reading);
  const view = () => {
    const current = window();
    return current ? windowView(current) : null;
  };
  const busy = () => props.watch.reading(props.account.account_id);
  const valued = () => !busy() && view()?.percent !== null && view();
  const room = () =>
    (props.account.reading.state === "stale" ? staleRoom : labelRoom)[
      valued() ? "bar" : "reason"
    ];
  const said = () => {
    const current = view();
    const primary = window();
    if (primary?.name === "month") return windowName(primary);
    return (
      readingText(props.account.reading)?.text ??
      strings.usage.list(
        [current?.note ?? null, current?.end ?? null].filter(
          (part) => part !== null,
        ),
      )
    );
  };
  return (
    <li class="usage-item" data-account={props.account.account_id}>
      <button
        type="button"
        class="usage-row usage-limit"
        data-usage-row
        data-state={props.account.reading.state}
        aria-expanded={props.open ? "true" : "false"}
        onClick={() => props.onToggle()}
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
        <span class="usage-limit-text" title={said()}>
          {busy() ? text.reading : said()}
        </span>
        <StaleChip account={props.account} />
      </button>
      <AccountObservations account={props.account} />
      <Show when={needsQwenConsole(props.account)}>
        <QwenConsoleAction account={props.account} hint />
      </Show>
      <Show when={props.open}>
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
  const own = () =>
    props.accounts.filter((account) => account.place !== "other");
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
      <ul aria-label={text.listLabel}>
        <AccountLines
          accounts={shown()}
          watch={props.watch}
          cut={cut}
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

const columns = 6;

function AccountCells(props: RowProps) {
  const reading = () => props.account.reading;
  const cell = (kind: "five_hour" | "week" | "other") => {
    const window = () => classWindow(reading(), kind);
    return (
      <Show
        when={window()}
        fallback={<span class="muted">{text.noWindow}</span>}
      >
        {(current) => (
          <WindowValue window={current()} muted={reading().state === "stale"} />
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
        data-open={props.open ? "" : undefined}
        onClick={(event) => {
          const target = event.target;
          if (target instanceof Element && target.closest("button, a")) return;
          props.onToggle();
        }}
      >
        <th scope="row">
          <button
            type="button"
            class="usage-open"
            data-usage-row
            aria-expanded={props.open ? "true" : "false"}
            title={props.account.label}
            onClick={() => props.onToggle()}
          >
            <ClientMark client={props.account.client} />
            <span class="usage-name" translate="no">
              {props.account.label}
            </span>
            <span class="visually-hidden">
              {clientName(props.account.client)}
            </span>
          </button>
          <AccountObservations account={props.account} />
        </th>
        <Show
          when={readingText(reading())}
          fallback={
            <>
              <td>{cell("five_hour")}</td>
              <td>{cell("week")}</td>
              <td>
                <Show when={classWindow(reading(), "other")}>
                  {(other) => (
                    <span class="usage-other">
                      <span>{windowName(other())}</span>
                      <WindowValue
                        window={other()}
                        muted={reading().state === "stale"}
                      />
                    </span>
                  )}
                </Show>
                <Show when={props.account.qwen_console_why}>
                  <QwenConsoleAction account={props.account} hint />
                </Show>
              </td>
            </>
          }
        >
          {(said) => (
            <td colspan="3" class="muted">
              {said().text}
              <Show when={needsQwenConsole(props.account)}>
                <QwenConsoleAction account={props.account} hint />
              </Show>
            </td>
          )}
        </Show>
        <td>
          <Show
            when={!props.watch.reading(props.account.account_id)}
            fallback={text.reading}
          >
            <ReadTime account={props.account} />{" "}
            <StaleChip account={props.account} />
          </Show>
        </td>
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
      </tr>
      <Show when={props.open}>
        <tr class="usage-detail-line">
          <td colspan={columns}>
            <AccountDetail account={props.account} watch={props.watch} />
          </td>
        </tr>
      </Show>
    </>
  );
}

/** When the reading was taken; nothing for an account without one. */
function ReadTime(props: { account: LimitsAccount }) {
  const at = () =>
    "read_at" in props.account.reading ? props.account.reading.read_at : null;
  return <Show when={at()}>{(time) => strings.usage.moment(time())}</Show>;
}

interface Group {
  id: string;
  client: LimitsAccount["client"] | null;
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
      { id: "own", client: null, title: null, accounts: own },
      { id: "others", client: null, title: text.othersTitle, accounts: others },
    ].filter((group) => group.accounts.length > 0);
  }
  const groups: Group[] = [];
  for (const account of accounts) {
    const last = groups.at(-1);
    if (last && last.client === account.client)
      last.accounts = [...last.accounts, account];
    else
      groups.push({
        id: account.client,
        client: account.client,
        title: clientName(account.client),
        accounts: [account],
      });
  }
  return groups;
}

function AccountTable(props: {
  accounts: readonly LimitsAccount[];
  scoped: boolean;
  watch: LimitsWatch;
  open: string | null;
  onToggle: (id: string) => void;
}) {
  const groups = createMemo(() => groupsOf(props.accounts, props.scoped));
  return (
    <table class="usage-table usage-limits-table" aria-label={text.listLabel}>
      <thead>
        <tr>
          <th scope="col">{text.columns.account}</th>
          <th scope="col">{text.classes.five_hour}</th>
          <th scope="col">{text.classes.week}</th>
          <th scope="col">{text.columns.other}</th>
          <th scope="col">{text.columns.read}</th>
          <th scope="col">{text.columns.projects}</th>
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
                  <th colspan={columns} scope="rowgroup">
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
