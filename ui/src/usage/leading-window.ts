// Which window speaks for an account where there is room for one (docs/contracts/usage.md 2.3). The
// core chooses its `headline` by the same rule; every place that chooses among windows itself goes
// by this one.
import type {
  Common_AccountLimitWindow,
  Common_UsageLimitWindow,
} from "../ipc/wire.generated";

/** A window of a reading. Without `state` it is a current one. */
type Ranked = Pick<
  Common_AccountLimitWindow,
  "name" | "model" | "used_percent" | "reached"
> & { state?: Common_UsageLimitWindow["state"] };

/** The week of the apps that a person connected to the account. No agent runs under it. */
export const isAppsWeek = (name: string): boolean =>
  name === "seven_day_oauth_apps";

/** Whether the window limits one model alone. The vendor can leave out which one it is. */
export const isOfOneModel = ({ name, model }: Ranked): boolean =>
  model !== undefined || name.startsWith("seven_day_scoped.");

/**
 * The windows that count for an agent: those of all models and those of the models that the core
 * names with its tab (`Terminal.limit_models`).
 */
export const windowsOf = <Window extends Ranked>(
  windows: readonly Window[],
  models: readonly string[] = [],
): Window[] =>
  windows.filter(
    (window) =>
      !isAppsWeek(window.name) &&
      (!isOfOneModel(window) ||
        (window.model !== undefined && models.includes(window.model))),
  );

const isCurrent = ({ state = "current" }: Ranked): boolean =>
  state === "current";

/** What counts, the weightiest first: a window of all models, then a used-up one, then by percent. */
const rank = (window: Ranked): number[] => {
  const known = window.reached || window.used_percent !== null;
  return [
    Number(isCurrent(window) && known),
    Number(!isOfOneModel(window)),
    Number(isCurrent(window)),
    Number(window.reached),
    window.used_percent ?? -1,
  ];
};

function ahead(window: Ranked, than: Ranked): boolean {
  const other = rank(than);
  const differs = rank(window)
    .map((value, index) => value - (other[index] ?? 0))
    .find((difference) => difference !== 0);
  return (differs ?? 0) > 0;
}

/**
 * The first of the windows by that rule; the week of the connected apps never is. Of two alike, the
 * core's `headline` leads. A core from before this rule can name a window that others are ahead of.
 */
export function leadingWindow<Window extends Ranked>(
  windows: readonly Window[],
  headline?: string | null,
): Window | null {
  const counting = windows.filter(({ name }) => !isAppsWeek(name));
  return counting.reduce<Window | null>(
    (best, window) => (best && !ahead(window, best) ? best : window),
    counting.find(({ name }) => name === headline) ?? null,
  );
}

/**
 * The models that have used up a week of their own, as the vendor names them, beside the windows
 * that are `shown`. None while a window of all models is used up: then no model can start.
 */
export function modelsUsedUp<Window extends Ranked>(
  windows: readonly Window[],
  shown: readonly Window[] = [],
): string[] {
  const leading = leadingWindow(windows);
  if (!leading || (leading.reached && !isOfOneModel(leading))) return [];
  const models = windows
    .filter((window) => window.reached && isCurrent(window))
    .filter((window) => !shown.includes(window))
    .flatMap(({ model }) => model ?? []);
  return [...new Set(models)];
}
