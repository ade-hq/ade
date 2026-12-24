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

/** The line of a start on a chosen client that has no room; a hold and an overload say more. */
export function chosenClientText(
  code: string,
  details: Record<string, unknown>,
): string | undefined {
  const client = code === "no_account" ? chosenClient(details) : undefined;
  const { reason, retry_at } = details;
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
 * `running`: the role's earlier agent works on.
 */
export function overloadedText(
  code: string,
  details: Record<string, unknown>,
  running = false,
): string | undefined {
  const first = code === "no_account" ? passing(details) : undefined;
  if (first?.reason !== "capacity_block" || !first.model) return undefined;
  const { noneFree, noneFreeRunning } = strings.core.overloaded;
  return (running ? noneFreeRunning : noneFree)(
    modelName(first.model),
    first.until,
  );
}

/**
 * ADE-519: the line of a start that only slowing down near a limit refused; undefined for every
 * other error. `running`: the role's earlier agent works on.
 */
export function slowedText(
  code: string,
  details: Record<string, unknown>,
  running = false,
): string | undefined {
  if (code !== "no_account" || !details.slowed_from || code) return undefined;
  const { retry_at } = details;
  const { noneFree, noneFreeRunning } = strings.core.slowed;
  return (running ? noneFreeRunning : noneFree)(
    typeof retry_at === "string" ? retry_at : undefined,
  );
}
