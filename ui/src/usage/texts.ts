// What the views say about a result of the core (docs/contracts/usage.md
// section 1, 2.2 to 2.5, 3.4, 3.6, 6.5). An unknown value is named, never
// drawn as a number: a function that has no number to give returns null.
import type {
  Common_UsageCoverage,
  Common_UsageLimitShare,
  Common_UsageLimitWindow,
  Common_UsagePaceReason,
} from "../ipc/wire.generated";
import { quotaRemaining } from "../i18n/quota";
import { modelName } from "../clients/model-name";
import { strings } from "../strings";
import type {
  LimitsAccount,
  ModelRow,
  Rate,
  SpendFilter,
  SpendRow,
} from "./usage-source";

const limits = strings.usage.limits;
const spend = strings.usage.spend;

export type Reading = LimitsAccount["reading"];
export type LimitWindow = Common_UsageLimitWindow;
export type Tokens = SpendRow["tokens"];
export type Equivalent = SpendRow["equivalent"];
export type SpendKey = SpendRow["key"];

export function clientName(client: LimitsAccount["client"]): string {
  return strings.accounts.clients[client];
}

type ModelIdentity = Pick<ModelRow, "model">;

export function modelLabel({ model }: ModelIdentity): string {
  return model === null ? strings.usage.models.unknown : modelName(model);
}

export function modelLabelTitle(model: ModelIdentity): string {
  const label = modelLabel(model);
  return model.model && model.model !== label
    ? `${label}\n${model.model}`
    : label;
}

// ---------------------------------------------------------------- «Лимиты»

/** A window as drawn: a bar only where the vendor gave a percent for now. */
export interface WindowView {
  percent: number | null;
  /** «исчерпан», «окно сброшено в 14:00, новых данных нет»… */
  note: string | null;
  /** «сброс 14:00», «сброс не позже 14:00». */
  end: string | null;
}

export function windowView(window: LimitWindow): WindowView {
  const past = window.ends_at ?? window.resets_at;
  if (window.state !== "current" && past !== null)
    return {
      percent: null,
      note:
        window.state === "reset" ? limits.wasReset(past) : limits.ended(past),
      end: null,
    };
  const end =
    window.ends_at === null || window.ends_by === "none"
      ? null
      : window.ends_by === "reset"
        ? limits.resets(window.ends_at)
        : limits.notLater(window.ends_at);
  if (window.used_percent !== null)
    return {
      percent: window.used_percent,
      note: window.reached ? limits.reached : null,
      end,
    };
  if (window.reached)
    return {
      percent: null,
      note: limits.quotaReached,
      end: end ?? limits.resetUnknown,
    };
  return { percent: null, note: limits.noPercent, end };
}

/** The models that share a window: «Gemini» of Antigravity's «Gemini Models.weekly». */
export const windowGroup = (name: string): string | undefined =>
  limits.groups[name.split(".")[0] ?? ""];

/** «30 дней», «12 часов»: a length without a word of its own. */
export function windowLength(minutes: number): string {
  const [value, unit] =
    minutes % 1_440 === 0
      ? [minutes / 1_440, "day"]
      : minutes % 60 === 0
        ? [minutes / 60, "hour"]
        : [minutes, "minute"];
  return new Intl.NumberFormat(strings.locale, {
    style: "unit",
    unit,
    unitDisplay: "long",
  }).format(value);
}

/** How long a window is, in words: «5 ч», «Неделя», «30 дней»; «Квота» and
 * the like where the client gives no length. */
function windowPeriod(window: LimitWindow): string {
  if (window.class !== "other") return limits.classes[window.class];
  const { name, window_minutes: minutes } = window;
  if (name === "quota" || name === "spend_limit" || name === "month")
    return limits.names[name];
  if (minutes) return windowLength(minutes);
  // The core names OpenCode's windows in words; any other name is an id.
  return name.startsWith("OpenCode ") ? name : limits.names.other;
}

/** The client's limit on all it runs, not one kept beside it. */
const isMain = (name: string): boolean =>
  /^(five_hour|seven_day|(codex\.)?(primary|secondary))$/.test(name);

/** The window by its length, and by its models or its limit where another one
 * is as long. The client's own name of it is an id and is never shown. */
export function windowName(
  window: LimitWindow,
  among: readonly LimitWindow[] = [],
): string {
  const period = windowPeriod(window);
  const models = window.model ?? windowGroup(window.name);
  if (models) return `${period} (${models})`;
  const alike = among.filter((other) => windowPeriod(other) === period);
  if (alike.length < 2) return period;
  const unnamed = alike.filter(
    ({ name, model }) => !model && !windowGroup(name),
  );
  const place = (list: readonly LimitWindow[]) =>
    list.findIndex(({ name }) => name === window.name) + 1;
  // Without a length the name itself says «лимит», so a number is enough.
  if (period === limits.names.other)
    return unnamed.length > 1 ? limits.otherLimit(place(unnamed)) : period;
  if (isMain(window.name)) return `${period} (${limits.mainLimit})`;
  const separate = unnamed.filter(({ name }) => !isMain(name));
  return `${period} (${limits.separateLimit(separate.length > 1 ? place(separate) : null)})`;
}

/** The order of the core's headline: spent, then by percent, as listed. */
function ahead(window: LimitWindow, than: LimitWindow): boolean {
  const current = (item: LimitWindow) => (item.state === "current" ? 1 : 0);
  const reached = (item: LimitWindow) => (item.reached ? 1 : 0);
  const percent = (item: LimitWindow) => item.used_percent ?? -1;
  return (
    (current(window) - current(than) ||
      reached(window) - reached(than) ||
      percent(window) - percent(than)) > 0
  );
}

/** The window a column of one class shows: its most used one. */
export function classWindow(
  reading: Reading,
  kind: LimitWindow["class"],
): LimitWindow | null {
  if (!("windows" in reading)) return null;
  return reading.windows
    .filter((window) => window.class === kind)
    .reduce<LimitWindow | null>(
      (best, window) => (best && !ahead(window, best) ? best : window),
      null,
    );
}

/** The one window of a phone's row: the core's headline, or the first one. */
export function rowWindow(reading: Reading): LimitWindow | null {
  if (!("windows" in reading)) return null;
  return (
    reading.windows.find((window) => window.name === reading.headline) ??
    reading.windows[0] ??
    null
  );
}

/** Why a reading has no windows, with what adehq cannot tell about it. */
export function readingText(
  reading: Reading,
  client?: LimitsAccount["client"],
): { text: string; detail: string | null } | null {
  if (reading.state === "empty") {
    // For OpenCode this is a failed read alone: «reports no limits» is a reason of its own.
    if (reading.source === "open_code2_console")
      return { text: limits.openCode.unread, detail: null };
    return {
      text: reading.why
        ? limits.why[reading.why]
        : limits.empty(reading.read_at, limits.through[reading.source]),
      detail: limits.emptyDetail,
    };
  }
  if (reading.state !== "none") return null;
  if (reading.why === "opencode_no_windows")
    return {
      text: limits.why[reading.why],
      detail: limits.openCode.noWindowsDetail,
    };
  if (reading.why === "no_reading" && client === "open_code2")
    return { text: limits.openCode.waiting, detail: null };
  if (reading.why === "agy_no_windows")
    return {
      text: limits.why[reading.why],
      detail: reading.checked_at
        ? `${limits.agyChecked(reading.checked_at)}. ${limits.agyDetail}`
        : limits.agyDetail,
    };
  return {
    text: limits.why[reading.why],
    detail: null,
  };
}

/** A reported window stands through a read, including reset or unknown values. */
export function hasLimitWindows(reading: Reading): boolean {
  return "windows" in reading && reading.windows.length > 0;
}

/** The reasons that stop every start in their window. */
const stops: readonly Common_UsagePaceReason["reason"][] = [
  "no_room",
  "reserve_reached",
  "new_worker_room",
];

/** «Новым агентам осталось 38 %» beside a window; null where nobody knows. At
 * the bound itself a start is still possible, so no room left alone does not
 * say that there is none. */
export function roomText(
  window: LimitWindow,
  { pace, ceiling }: Pick<LimitsAccount, "pace" | "ceiling">,
): string | null {
  const room = window.room_percent;
  if (room === undefined) return null;
  const used = window.used_percent ?? 0;
  // The vendor's own end and the ceiling stop starts without a reason.
  const stopped =
    window.reached ||
    used >= Math.min(100, ceiling?.limit_percent ?? 100) ||
    (pace?.reasons ?? []).some(
      (reason) =>
        reason.window === window.name && stops.includes(reason.reason),
    );
  if (stopped) return limits.pace.noRoom;
  return limits.pace.room(
    strings.quota.amount(room, "short") ?? `< ${strings.percentOf(1)}`,
  );
}

/** Why new agents leave the account alone, what that changes and until when;
 * null for a weekly pace whose times the core left out. */
export function paceText(
  reason: Common_UsagePaceReason,
  windows: readonly LimitWindow[],
): string | null {
  const { pace } = limits;
  const shown = windows.find((window) => window.name === reason.window);
  const name = shown ? windowName(shown, windows) : limits.names.other;
  const remaining = quotaRemaining(reason.used_percent);
  const left = strings.quota.left(remaining);
  const until = pace.until(reason.until);
  switch (reason.reason) {
    case "claude_week_spare":
      return pace.claude_week_spare(left, until);
    case "weekly_pace":
      return reason.runs_out_at && reason.until
        ? pace.weekly_pace(reason.runs_out_at, reason.until)
        : null;
    default: {
      const code =
        remaining === 0 &&
        (reason.reason === "reserve_reached" ||
          reason.reason === "new_worker_room")
          ? "no_room"
          : reason.reason;
      return pace[code](
        name,
        left,
        until,
        reason.some_models ? pace.onTheseModels : pace.here,
      );
    }
  }
}

/** The label of the window selected by the share gate. */
export function shareWindowName(
  name: string | null,
  reading?: Reading,
): string | null {
  if (name === null) return null;
  const windows = reading && "windows" in reading ? reading.windows : [];
  const window = windows.find((item) => item.name === name);
  if (window) return windowName(window, windows);
  const group = windowGroup(name);
  const label = /^(seven_day|secondary)(?:[._]|$)|\.(secondary|weekly)$/u.test(
    name,
  )
    ? limits.classes.week
    : /^(five_hour|primary)(?:[._]|$)|\.(primary|session)$/u.test(name)
      ? limits.classes.five_hour
      : null;
  return label && group ? `${label} (${group})` : label;
}

/** The subscription's ceiling, or a project's limit of it, with when it lifts.
 * Null without a limit: nothing acts on the number then, and where adehq has
 * recorded no use it is the whole account's (docs/contracts/accounts.md 4.4). */
export function shareText(
  kind: "ceiling" | "share",
  share: Common_UsageLimitShare,
  account: LimitsAccount,
): string | null {
  const { gate, limit_percent: limit } = share;
  if (limit === null) return null;
  if (share.basis === "zero_limit")
    return kind === "ceiling" ? limits.ceilingZero : limits.shareZero;
  const qwenQuota =
    account.client === "qwen_code" && "windows" in account.reading;
  const used = gate.percent === null ? null : strings.quota.used(gate.percent);
  const state = (): string => {
    switch (share.basis) {
      case "reached":
        if (kind === "ceiling")
          return qwenQuota && gate.resets_at === null
            ? limits.quotaReachedCeiling
            : limits.windowReached;
      // The account's window is spent, the project's part of it is what counts.
      // falls through
      case "observed":
        return used ?? limits.unknown;
      case "no_current_window":
        return kind === "ceiling" ? limits.noCurrentWindow : limits.shareReset;
      default:
        return kind === "share" && qwenQuota
          ? limits.qwenShare
          : limits.unknown;
    }
  };
  const until =
    gate.state === "at" && gate.resets_at !== null
      ? share.inferred_end
        ? limits.notLater(gate.resets_at)
        : limits.until(gate.resets_at)
      : null;
  const said = until === null ? state() : strings.usage.list([state(), until]);
  const of = strings.percentOf(limit);
  if (kind === "ceiling") return limits.ceiling(of, said);
  // A share that is set has no state only where use cannot be measured (accounts.md 4.4).
  if (gate.state === "none")
    return limits.share(of, strings.accounts.unmeasured.notCounted);
  return gate.state === "at"
    ? limits.shareReached(of, said)
    : limits.share(of, said);
}

/** A measured project share uses the same attribution text as Overview. */
export function projectShareText(
  share: Common_UsageLimitShare,
  account: LimitsAccount,
): string | null {
  const { gate, limit_percent: limit } = share;
  if (
    share.basis === "observed" &&
    gate.state === "under" &&
    gate.percent !== null
  )
    return strings.quota.projectUsed(
      gate.percent,
      limit,
      shareWindowName(gate.window, account.reading),
    );
  return shareText("share", share, account);
}

// ------------------------------------------------------ «Расход», «Модели»

export function allTokens(tokens: Tokens): number {
  return (
    tokens.input_tokens +
    tokens.cache_write_tokens +
    tokens.cache_read_tokens +
    tokens.output_tokens
  );
}

/** «≈ 0,66 $ по ценам API», «от…», «не меньше…» or «нет цены». */
export function priceText(
  row: { equivalent: Equivalent; tokens: Tokens },
  inColumn = false,
): string {
  const { equivalent } = row;
  const amount = strings.money(equivalent.amount_micros);
  const text = inColumn ? spend.cell : spend;
  switch (equivalent.state) {
    case "priced":
      return equivalent.lower_bound
        ? text.pricedFrom(amount)
        : text.priced(amount);
    case "partial":
      return text.partial(
        amount,
        strings.portion(equivalent.unpriced_tokens, allTokens(row.tokens)),
      );
    case "none":
      return spend.unpriced;
  }
}

/** Compact prices for Overview and Spend. A partial price reads «от 0,66 $ API», with the API suffix omitted in a price column. */
export function priceShort(
  row: { equivalent: Equivalent },
  inColumn = false,
): string {
  const { equivalent } = row;
  const amount = strings.moneyShort(equivalent.amount_micros);
  const text = inColumn ? spend.cell : spend.short;
  switch (equivalent.state) {
    case "priced":
      return equivalent.lower_bound
        ? text.pricedFrom(amount)
        : text.priced(amount);
    case "partial":
      return inColumn ? text.pricedFrom(amount) : spend.short.partial(amount);
    case "none":
      return spend.unpriced;
  }
}

/** The site and date of each price a row used, once each. */
export function rateTexts(
  ids: readonly string[],
  rates: readonly Rate[],
): string[] {
  const texts = rates
    .filter((rate) => ids.includes(rate.id))
    .map((rate) =>
      spend.rate(siteOf(rate.source), strings.calendarDay(rate.from)),
    );
  return [...new Set(texts)];
}

function siteOf(source: string): string {
  return URL.canParse(source) ? new URL(source).hostname : source;
}

/** One row's identity across answers, so an open row stays open. */
export function keyId(key: SpendKey): string {
  switch (key.kind) {
    case "project":
    case "account":
    case "role":
      return `${key.kind}:${key.id}`;
    case "model":
      return `model:${key.client}:${key.model}`;
    case "no_account":
    case "no_model":
      return `${key.kind}:${key.client}`;
    case "rest":
      return "rest";
  }
}

export function keyModelId(key: SpendKey): string | undefined {
  return key.kind === "model" ? key.model : undefined;
}

export function keyLabel(key: SpendKey): string {
  switch (key.kind) {
    case "project":
    case "account":
    case "role":
      return key.label;
    case "model":
      return modelName(key.model);
    case "no_account":
      return spend.noAccount(clientName(key.client));
    case "no_model":
      return spend.noModel(clientName(key.client));
    case "rest":
      return spend.rest(key.rows);
  }
}

/** How many first characters each name has in common with another one. */
export function sharedStarts(
  names: readonly string[],
): ReadonlyMap<string, number> {
  const shared = new Map<string, number>();
  // Sorted, the name with the longest common start is a neighbour.
  const sorted = [...new Set(names)].sort();
  for (const [index, name] of sorted.entries()) {
    const before = sorted[index - 1];
    if (before === undefined) {
      shared.set(name, 0);
      continue;
    }
    let length = 0;
    while (length < before.length && before[length] === name[length]) length++;
    shared.set(name, length);
    shared.set(before, Math.max(length, shared.get(before) ?? 0));
  }
  return shared;
}

/**
 * Where a row with room for `room` characters starts a name: at 0 when its
 * beginning tells it from the others, else at a word close enough to the
 * first character that does.
 */
export function nameCut(name: string, shared: number, room: number): number {
  // The last character of the room is «…».
  if (name.length <= room || shared < room - 1) return 0;
  // «…» at both ends now, and the telling character between them.
  const first = shared + 3 - room;
  for (let at = first - 1; at < shared && at + 1 < name.length; at++)
    if (/[\s/\-._@:]/.test(name[at] ?? "")) return at + 1;
  return first;
}

/** What opening a row asks (3.2); null for a row with nothing behind it. */
export function detailOf(
  key: SpendKey,
  scope: string | null,
): {
  filter: SpendFilter;
  by: "project" | "account" | "model" | "role";
} | null {
  const within: SpendFilter = scope === null ? {} : { project_id: scope };
  switch (key.kind) {
    case "project":
      return { filter: { ...within, project_id: key.id }, by: "role" };
    case "account":
      return { filter: { ...within, account_id: key.id }, by: "model" };
    case "model":
      return {
        filter: { ...within, client: key.client, model: key.model },
        by: scope === null ? "project" : "role",
      };
    case "role":
      return { filter: { ...within, role_id: key.id }, by: "model" };
    case "no_account":
      return {
        filter: { ...within, client: key.client, account_id: null },
        by: "model",
      };
    case "no_model":
      return {
        filter: { ...within, client: key.client, model: "" },
        by: "role",
      };
    case "rest":
      return null;
  }
}

/** Launches with no recorded usage; never shown as zero use. */
export function missingLaunches(coverage: Common_UsageCoverage): number {
  return coverage.clients.reduce(
    (sum, client) => sum + client.launches - client.with_usage,
    0,
  );
}

/** One line per client with such launches, and whether the causes apply. */
export function coverageTexts(coverage: Common_UsageCoverage): {
  lines: string[];
  causes: boolean;
} {
  const missing = coverage.clients.filter(
    (client) => client.launches > client.with_usage,
  );
  return {
    lines: missing.map((client) => {
      const name = clientName(client.client);
      const count = client.launches - client.with_usage;
      return client.intake === "not_built"
        ? spend.notBuilt(name, count)
        : spend.withoutUsage(name, count, client.launches);
    }),
    causes: missing.some((client) => client.intake === "supported"),
  };
}
