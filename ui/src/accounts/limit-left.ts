import type {
  Common_Account,
  Common_AccountLimitWindow,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { windowGroup, windowLength } from "../usage/texts";

const minute = 60_000;
const weekMinutes = 7 * 24 * 60;
const text = strings.core.limitLeft;
type LimitAccount = Pick<
  Common_Account,
  "client" | "kind" | "label" | "limits"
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

function period(window: Common_AccountLimitWindow): string {
  const name = window.name.split(".").at(-1) ?? window.name;
  if (isWeek(window)) return text.week;
  if (
    window.window_minutes === 300 ||
    name === "five_hour" ||
    name === "session"
  )
    return text.fiveHours;
  if (window.window_minutes === 1_440 || name === "daily") return text.day;
  if (name === "monthly") return text.month;
  if (name === "quota" || name === "spend_limit")
    return strings.usage.limits.names[name].toLowerCase();
  if (window.window_minutes !== null)
    return windowLength(window.window_minutes);
  return name;
}

function isWeek(window: Common_AccountLimitWindow): boolean {
  return (
    window.window_minutes === weekMinutes ||
    window.name.startsWith("seven_day") ||
    window.name.endsWith(".weekly")
  );
}

function windowLabel(window: Common_AccountLimitWindow): string {
  const name = period(window);
  const scope = window.model ?? windowGroup(window.name);
  return scope ? `${name} (${scope})` : name;
}

function limitLeft(
  account: LimitAccount,
  model: string,
  now: number,
  preview = false,
): string {
  if (account.kind === "api_key") return text.apiKey;
  const reading = account.limits;
  if (!reading) return text.unknown;

  const relevantWindows = reading.windows.filter((window) =>
    relevant(account, window, model),
  );
  const current = relevantWindows.filter(
    ({ resets_at }) => !resets_at || Date.parse(resets_at) > now,
  );
  const measured = current
    .filter(({ reached, used_percent }) => reached || used_percent !== null)
    .sort((a, b) => Number(isWeek(b)) - Number(isWeek(a)));
  const reached: string[] = [];
  const left: string[] = [];
  let previewWeek: string | undefined;
  for (const window of measured) {
    const reset = window.resets_at ? text.reset(window.resets_at, now) : "";
    const used = window.used_percent ?? 100;
    if (window.reached || used >= 100) {
      const scoped =
        measured.length > 1 || window.model || windowGroup(window.name);
      const line = scoped
        ? text.reachedWindow(windowLabel(window))
        : text.reached;
      reached.push(reset ? `${line}, ${reset}` : line);
      continue;
    }

    const remaining = 100 - used;
    if (
      preview &&
      measured.length === 1 &&
      isWeek(window) &&
      !window.model &&
      !windowGroup(window.name) &&
      remaining >= 1
    ) {
      const line = text.weekLeft(100 - Math.floor(remaining));
      previewWeek = remaining <= 10 && reset ? `${line}, ${reset}` : line;
      continue;
    }
    const value =
      remaining < 1
        ? text.lessThanOne
        : strings.percentOf(Math.floor(remaining));
    const line = `${windowLabel(window)} ${value}`;
    left.push(remaining <= 10 && reset ? `${line} (${reset})` : line);
  }

  const awaitingReading = relevantWindows.length > 0 && current.length === 0;
  const leftLine =
    previewWeek ?? (left.length ? text.left(left.join(", ")) : undefined);
  const line =
    [...reached, leftLine].filter(Boolean).join(" · ") ||
    (awaitingReading ? text.awaitingReading : text.unknown);
  return now - Date.parse(reading.read_at) > 60 * minute
    ? text.asOf(line, reading.read_at, now)
    : line;
}

/** Vendor quota from the saved reading. This does not decide admission. */
export function accountLimitLeft(
  account: LimitAccount,
  model: string,
  now: number,
): string {
  return limitLeft(account, model, now);
}

/** The same stored reading, for the account already named by the launch preview. */
export function previewLimitLeft(
  account: LimitAccount,
  model: string,
  now: number,
): string {
  const line = limitLeft(account, model, now, true);
  return text.now(
    account.label,
    line.charAt(0).toLocaleLowerCase(strings.locale) + line.slice(1),
  );
}
