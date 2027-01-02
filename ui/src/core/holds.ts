// An account on hold, an overloaded model and a chosen client that the plan
// cannot start (docs/contracts/pick.md): how every screen that meets one says
// until when, and where the hold is lifted.
import { modelName } from "../clients/model-name";
import { settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import { clientNames } from "../terminal/agents";
import { pickPolicySetting } from "./settings-registry";

const text = strings.core.held;
const chosenWords = strings.core.launchAccount.chosenClient;

/** «Аккаунты на паузе», where a hold is lifted. */
export const holdsHref = () => settingsHref(pickPolicySetting);

interface Passing {
  reason: "account_held" | "capacity_block";
  model: string;
  until: string;
}

/**
 * What keeps a plan's account out by itself and ends without the person: a hold
 * or its overloaded model, the earliest end first. A slowdown speaks before
 * both: it names the account that would have started (usage.md 2.8).
 */
function passing(details: Record<string, unknown>): Passing | undefined {
  const { candidates, slowed_from } = details;
  if (!Array.isArray(candidates) || slowed_from) return undefined;
  return candidates
    .flatMap((candidate: unknown): Passing[] => {
      if (typeof candidate !== "object" || candidate === null) return [];
      if (!("reasons" in candidate) || !("until" in candidate)) return [];
      const { reasons, until } = candidate;
      if (!Array.isArray(reasons) || reasons.length !== 1) return [];
      const reason: unknown = reasons[0];
      if (reason !== "account_held" && reason !== "capacity_block") return [];
      const model = "model" in candidate ? candidate.model : undefined;
      return typeof until === "string"
        ? [{ reason, model: typeof model === "string" ? model : "", until }]
        : [];
    })
    .sort((a, b) => a.until.localeCompare(b.until))[0];
}

/** The client that somebody chose, which the plan's refusal names. */
const chosenClient = (details: Record<string, unknown>) =>
  Array.isArray(details.candidates)
    ? Object.entries(clientNames).find(([key]) => key === details.client)?.[1]
    : undefined;

/** Why the plan starts nothing on the chosen client. */
export function chosenClientLine(
  client: string,
  reason: unknown,
  until: string | undefined,
  /** Said when the plan has no model of the client, as the screen lets one be chosen. */
  noModel: (client: string) => string = chosenWords.noModel,
): string {
  switch (reason) {
    case "client_not_in_table":
      return noModel(client);
    case "no_account_in_plan":
      return chosenWords.noAccount(client);
    default:
      return chosenWords.noRoom(client, until);
  }
}

/** Every account may charge, so it is not room that they lack (ADE-946). */
const onlyMetered = ({ candidates }: Record<string, unknown>) =>
  Array.isArray(candidates) &&
  candidates.length > 0 &&
  candidates.every(
    (row: { reasons?: unknown } | null) =>
      Array.isArray(row?.reasons) && row.reasons[0] === "metered",
  );

/** The line of a start on a chosen client that has no room; a hold and an overload say more. */
export function chosenClientText(
  code: string,
  details: Record<string, unknown>,
): string | undefined {
  const client = code === "no_account" ? chosenClient(details) : undefined;
  const { reason, retry_at } = details;
  if (onlyMetered(details)) return undefined;
  return (
    client &&
    chosenClientLine(
      client,
      reason,
      typeof retry_at === "string" ? retry_at : undefined,
    )
  );
}

/** The line of a start that a hold refused; undefined for every other error. */
export function heldText(
  code: string,
  details: Record<string, unknown>,
): string | undefined {
  if (code === "no_account") {
    const first = passing(details);
    if (first?.reason !== "account_held") return undefined;
    const client = chosenClient(details);
    return client
      ? chosenWords.held(client, first.until)
      : text.noneFree(first.until);
  }
  if (typeof details.until !== "string") return undefined;
  if (code === "account_unusable" && details.reason === "account_held")
    return text.account(details.until);
  if (code === "conflict" && details.reason === "pick_state_changed")
    return text.afterChoice(details.until);
  return undefined;
}

/**
 * The line of a start for which every model left is overloaded; undefined for every other error.
 * `running`: the role's earlier agent works on. `replacing`: its replacement was refused.
 */
export function overloadedText(
  code: string,
  details: Record<string, unknown>,
  running = false,
  replacing = false,
): string | undefined {
  const first = code === "no_account" ? passing(details) : undefined;
  if (first?.reason !== "capacity_block" || !first.model) return undefined;
  const { noneFree, noneFreeRunning } = strings.core.overloaded;
  const model = modelName(first.model);
  return running
    ? noneFreeRunning(model, first.until, replacing)
    : noneFree(model, first.until);
}

/**
 * ADE-519: the line of a start that only slowing down near a limit refused; undefined for every
 * other error. `running`: the role's earlier agent works on.
 */
export function slowedText(
  code: string,
  details: Record<string, unknown>,
  running = false,
  replacing = false,
): string | undefined {
  if (code !== "no_account" || !details.slowed_from) return undefined;
  const { retry_at } = details;
  const { noneFree, noneFreeRunning } = strings.core.slowed;
  const until = typeof retry_at === "string" ? retry_at : undefined;
  return running ? noneFreeRunning(until, replacing) : noneFree(until);
}

/** Out until a reset. */
const limitReasons = new Set([
  "vendor_limit_reached",
  "stopped_at_limit",
  "ceiling_reached",
  "share_reached",
  "overflow_maximum_exceeded",
  "no_room",
  "reserve_reached",
  "new_worker_room",
  "high_risk_margin",
]);
/** Out until the account's limits are read again. */
const unreadReasons = new Set([
  "limits_unknown",
  "vendor_limit_unknown",
  "ceiling_unknown",
  "share_unknown",
  "overflow_maximum_unknown",
]);
/** An account is out for its limits, reached or not read. */
export const isLimitReason = (reason: string) =>
  limitReasons.has(reason) || unreadReasons.has(reason);
const otherPassing = new Set(["account_held", "capacity_block", "burst_cap"]);
const signInReasons = new Set(["signed_out", "expired"]);

/** An account is out only until its limit has room again. */
export const isFullReason = (reason: string) => limitReasons.has(reason);

/** The plan names no account for a limit, and says when that ends. */
export const endsWithReset = ({
  reason,
  retry_at,
}: {
  reason?: string | null;
  retry_at?: string | null;
}) => !!retry_at && !!reason && limitReasons.has(reason);

/** Why the project's plan started nothing, and when it could. */
export type PlanRefusal =
  | { cause: "limits" | "unread" | "other"; until?: string }
  | { cause: "sign_in" }
  /** The only client that was weighed. */
  | { cause: "no_account"; client: string };

/**
 * ADE-631: a plan's refusal, or `undefined` for a start without a plan. An account is out for its
 * limit only when it needs nothing but time, as the core's own `retry_at` counts it.
 */
export function planRefusal(
  code: string,
  details: Record<string, unknown>,
): PlanRefusal | undefined {
  const { reason, candidates, retry_at } = details;
  if (code !== "no_account" || typeof reason !== "string") return undefined;
  // Said by a start without a plan (accounts.md 3.1).
  if (reason === "no_default") return undefined;
  const rows = (Array.isArray(candidates) ? candidates : []).flatMap(
    (row: unknown) => {
      if (typeof row !== "object" || row === null) return [];
      if (!("reasons" in row) || !Array.isArray(row.reasons)) return [];
      const client = "client" in row ? row.client : undefined;
      return [{ reasons: row.reasons as unknown[], client }];
    },
  );
  const has = (reasons: unknown[], group: Set<string>) =>
    reasons.some((each) => typeof each === "string" && group.has(each));
  const passes = rows.filter(({ reasons }) =>
    reasons.every(
      (each) =>
        typeof each === "string" &&
        [limitReasons, unreadReasons, otherPassing].some((of) => of.has(each)),
    ),
  );
  const until = typeof retry_at === "string" ? { until: retry_at } : {};
  if (passes.some(({ reasons }) => has(reasons, limitReasons)))
    return { cause: "limits", ...until };
  if (passes.some(({ reasons }) => has(reasons, unreadReasons)))
    return { cause: "unread", ...until };
  if (passes.length) return { cause: "other", ...until };
  if (rows.some(({ reasons }) => has(reasons, signInReasons)))
    return { cause: "sign_in" };
  const [first] = rows;
  const client = Object.entries(clientNames).find(
    ([key]) => key === first?.client,
  )?.[1];
  return client &&
    rows.every(
      (row) =>
        row.client === first?.client &&
        row.reasons.length === 1 &&
        row.reasons[0] === "no_account_in_plan",
    )
    ? { cause: "no_account", client }
    : { cause: "other", ...until };
}

/**
 * The account that a refused start names for the person to choose (accounts.md 3.4). Nothing is said
 * of one that the window does not know.
 */
export function byHandText(
  details: Record<string, unknown>,
  accounts: readonly { id: string; label: string }[],
): string | undefined {
  const account = accounts.find(({ id }) => id === details.by_hand);
  return account && strings.core.startByHand(account.label);
}

/** The line of a plan's refusal that no hold, overload, slowdown or chosen client explains. */
export function planRefusalText(
  code: string,
  details: Record<string, unknown>,
  running = false,
  replacing = false,
): string | undefined {
  const refusal = planRefusal(code, details);
  if (!refusal || details.reason === "project_paused") return undefined;
  const said =
    heldText(code, details) ??
    overloadedText(code, details) ??
    slowedText(code, details) ??
    chosenClientText(code, details);
  if (said !== undefined) return undefined;
  const words = strings.core.planRefused;
  switch (refusal.cause) {
    case "limits":
      return words.limits(running, refusal.until, replacing);
    case "unread":
      return words.unread(running, refusal.until, replacing);
    case "sign_in":
      return words.signIn(running, replacing);
    case "no_account":
      return chosenWords.noAccount(refusal.client);
    case "other":
      return words.other(running, refusal.until, replacing);
  }
}
