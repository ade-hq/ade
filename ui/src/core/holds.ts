// An account on hold (docs/contracts/pick.md): how every screen that meets one
// says until when, and where the hold is lifted.
import { settingsHref } from "../shell/section-list";
import { strings } from "../strings";
import { pickPolicySetting } from "./settings-registry";

const text = strings.core.held;

/** «Аккаунты на паузе», where a hold is lifted. */
export const holdsHref = () => settingsHref(pickPolicySetting);

/** The end of the hold that alone keeps a plan's account out, the earliest first. */
function planHold(candidates: unknown): string | undefined {
  if (!Array.isArray(candidates)) return undefined;
  return candidates
    .flatMap((candidate: unknown) => {
      if (typeof candidate !== "object" || candidate === null) return [];
      if (!("reasons" in candidate) || !("until" in candidate)) return [];
      const { reasons, until } = candidate;
      return Array.isArray(reasons) &&
        reasons.length === 1 &&
        reasons[0] === "account_held" &&
        typeof until === "string"
        ? [until]
        : [];
    })
    .sort()[0];
}

/** The line of a start that a hold refused; undefined for every other error. */
export function heldText(
  code: string,
  details: Record<string, unknown>,
): string | undefined {
  if (code === "no_account") {
    const until = planHold(details.candidates);
    return until && text.noneFree(until);
  }
  if (typeof details.until !== "string") return undefined;
  if (code === "account_unusable" && details.reason === "account_held")
    return text.account(details.until);
  if (code === "conflict" && details.reason === "pick_state_changed")
    return text.afterChoice(details.until);
  return undefined;
}
