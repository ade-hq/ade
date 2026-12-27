import { quotaRemaining } from "../i18n/quota";
import type {
  Common_Account,
  Common_AccountLimitWindow,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { windowGroup, windowLength } from "../usage/texts";
import { paidByKey } from "./clients";

const minute = 60_000;
const dayMinutes = 24 * 60;
const weekMinutes = 7 * dayMinutes;
const fiveHourMinutes = 5 * 60;
const text = strings.core.limitLeft;
type LimitAccount = Pick<
  Common_Account,
  "client" | "kind" | "label" | "limits" | "sign_in"
>;

const modelId = (name: string) =>
  name
    .slice(name.lastIndexOf("/") + 1)
    .trim()
    .toLowerCase();

function matchesModel(name: string, model: string): boolean {
  const tag = modelId(name);
  const id = modelId(model);
  return tag === id || id.split(/[-[]/).includes(tag);
}

function relevant(
  account: LimitAccount,
  window: Common_AccountLimitWindow,
  model: string,
): boolean {
  if (window.model && (!model || !matchesModel(window.model, model))) {
    return false;
  }
  if (account.client !== "antigravity") return true;
  const group = window.name.split(".")[0];
  const id = modelId(model);
  if (group === "Gemini Models")
    return !id.startsWith("claude-") && !id.startsWith("gpt-");
  if (group === "Claude and GPT models") return !id.startsWith("gemini-");
  return true;
}

function accountLimitPeriod(window: Common_AccountLimitWindow) {
  const name = window.name.split(".").at(-1) ?? window.name;
  if (isWeek(window)) return text.week;
  if (
    window.window_minutes === fiveHourMinutes ||
    name === "five_hour" ||
    name === "session"
  )
    return text.fiveHours;
  if (window.window_minutes === dayMinutes || name === "daily") return text.day;
  if (name === "monthly") return text.month;
  if (name === "quota" || name === "spend_limit")
    return strings.usage.limits.names[name].toLowerCase();
  if (window.window_minutes !== null)
    return windowLength(window.window_minutes);
  return undefined;
}

function isWeek(window: Common_AccountLimitWindow): boolean {
  return (
    window.window_minutes === weekMinutes ||
    window.name.startsWith("seven_day") ||
    window.name.endsWith(".weekly")
  );
}

function duration(window: Common_AccountLimitWindow): number {
  if (window.window_minutes !== null) return window.window_minutes;
  if (isWeek(window)) return weekMinutes;
  switch (window.name.split(".").at(-1)) {
    case "five_hour":
    case "session":
      return fiveHourMinutes;
    case "daily":
      return dayMinutes;
    case "monthly":
      return 30 * dayMinutes;
    default:
      return Number.MAX_SAFE_INTEGER;
  }
}

const remainingPercent = (window: Common_AccountLimitWindow) =>
  quotaRemaining(window.used_percent ?? 100, window.reached);

const beforeReset = ({ resets_at }: Common_AccountLimitWindow, now: number) =>
  !resets_at || Date.parse(resets_at) > now;

const measuredWindow = ({ reached, used_percent }: Common_AccountLimitWindow) =>
  reached || used_percent !== null;

/** The least remaining quota among current measured windows for this model. */
export function accountRemainingPercent(
  account: LimitAccount,
  model: string,
  now: number,
): number | undefined {
  const measured = accountLimitWindows(account, model).filter(
    (window) => beforeReset(window, now) && measuredWindow(window),
  );
  return measured.length
    ? Math.min(...measured.map(remainingPercent))
    : undefined;
}

export function windowLabel(
  window: Common_AccountLimitWindow,
  inParentheses = false,
): string {
  const name =
    accountLimitPeriod(window) ?? window.name.split(".").at(-1) ?? window.name;
  const scope = window.model ?? windowGroup(window.name);
  if (!scope) return name;
  return inParentheses ? `${name}, ${scope}` : `${name} (${scope})`;
}

export function accountLimitWindows(
  account: LimitAccount | undefined,
  model: string,
): Common_AccountLimitWindow[] {
  if (!account) return [];
  return (
    account.limits?.windows.filter((window) =>
      relevant(account, window, model),
    ) ?? []
  );
}

function limitLeft(
  account: LimitAccount,
  model: string,
  now: number,
  preview = false,
): string | undefined {
  if (account.kind === "api_key" || paidByKey(account)) return text.apiKey;
  const reading = account.limits;
  if (!reading) return undefined;

  const relevantWindows = accountLimitWindows(account, model);
  const current = relevantWindows.filter((window) => beforeReset(window, now));
  const measured = current
    .filter(measuredWindow)
    .sort(
      (a, b) =>
        remainingPercent(a) - remainingPercent(b) || duration(a) - duration(b),
    );
  const reached: string[] = [];
  const left: string[] = [];
  let previewWeek: string | undefined;
  for (const window of measured) {
    const reset = window.resets_at ? text.reset(window.resets_at, now) : "";
    const remaining = remainingPercent(window);
    if (remaining === 0) {
      const scoped =
        measured.length > 1 || window.model || windowGroup(window.name);
      const line = scoped
        ? text.reachedWindow(windowLabel(window))
        : text.reached;
      reached.push(reset ? `${line}, ${reset}` : line);
      continue;
    }

    const lowReset = remaining < 11 ? reset : "";
    if (
      preview &&
      measured.length === 1 &&
      isWeek(window) &&
      !window.model &&
      !windowGroup(window.name) &&
      remaining >= 1
    ) {
      const line = text.weekLeft(remaining);
      previewWeek = lowReset ? `${line}, ${lowReset}` : line;
      continue;
    }
    const value = strings.quota.amount(remaining);
    const line = `${windowLabel(window)} ${value}`;
    left.push(lowReset ? `${line} (${lowReset})` : line);
  }

  const awaitingReading = relevantWindows.length > 0 && current.length === 0;
  const leftLine =
    previewWeek ?? (left.length ? text.left(left.join(", ")) : undefined);
  const line = [...reached, leftLine].filter(Boolean).join(" · ");
  if (!line) return awaitingReading ? text.awaitingReading : undefined;
  return leftLine && now - Date.parse(reading.read_at) > 60 * minute
    ? text.asOf(line, reading.read_at, now)
    : line;
}

/** Only known quota or billing detail describes the closed account field. */
export const hasAccountLimitDetail = (
  account: LimitAccount | undefined,
  model: string,
  now: number,
): boolean => !!account && limitLeft(account, model, now) !== undefined;

/** Vendor quota from the saved reading. This does not decide admission. */
export function accountLimitLeft(
  account: LimitAccount,
  model: string,
  now: number,
): string {
  return limitLeft(account, model, now) ?? text.unknown;
}

/** The same stored reading, for the account already named by the launch preview. */
export function previewLimitLeft(
  account: LimitAccount,
  model: string,
  now: number,
): string {
  const line = limitLeft(account, model, now, true) ?? text.unknown;
  return text.now(
    account.label,
    line.charAt(0).toLocaleLowerCase(strings.locale) + line.slice(1),
  );
}
