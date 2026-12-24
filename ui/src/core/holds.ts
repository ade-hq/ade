// An account on hold and an overloaded model (docs/contracts/pick.md): how
// every screen that meets one says until when, and where the hold is lifted.
import { modelName } from "../clients/model-name";
import { settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import { pickPolicySetting } from "./settings-registry";

const text = strings.core.held;

/** «Аккаунты на паузе», where a hold is lifted. */
export const holdsHref = () => settingsHref(pickPolicySetting);

interface Passing {
  reason: "account_held" | "capacity_block";
  model: string;
  until: string;
}

/**
 * What keeps a plan's account out by itself and ends without the person: a hold
 * or its overloaded model, the earliest end first.
 */
function passing(candidates: unknown): Passing | undefined {
  if (!Array.isArray(candidates)) return undefined;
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

/** The line of a start that a hold refused; undefined for every other error. */
export function heldText(
  code: string,
  details: Record<string, unknown>,
): string | undefined {
  if (code === "no_account") {
    const first = passing(details.candidates);
    return first?.reason === "account_held"
      ? text.noneFree(first.until)
      : undefined;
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
  const first = code === "no_account" ? passing(details.candidates) : undefined;
  if (first?.reason !== "capacity_block" || !first.model) return undefined;
  const { noneFree, noneFreeRunning } = strings.core.overloaded;
  return (running ? noneFreeRunning : noneFree)(
    modelName(first.model),
    first.until,
  );
}
