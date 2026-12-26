// The use of a Qwen Code or an OpenCode subscription is never measured (accounts.md 4.4), so the
// page says what a ceiling and a limit do there and what they do not.
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountPlanGate,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { clientFacts } from "./clients";

export const unmeasured = (
  account: Pick<Common_Account, "client" | "kind"> | undefined,
): boolean =>
  account?.kind === "subscription" && !clientFacts[account.client].useMeasured;

/** The ceiling above 0 that stands on such an account: it refuses every start. */
export const standingCeiling = (
  account: Common_Account | undefined,
): number | null =>
  account && unmeasured(account) ? account.limit_ceiling_percent || null : null;

/** The client's name inside these sentences. */
export const unmeasuredName = (client: Common_AccountClient): string =>
  client === "open_code2" ? "OpenCode" : strings.accounts.clients[client];

/** A running agent of such a client is not stopped at a limit. */
export const notStopped = (client: Common_AccountClient): boolean =>
  !clientFacts[client].useMeasured;

/** The line about a limit of 0, naming the clients of these accounts; null when none needs it. */
export function zeroLimitNote(
  accounts: readonly Pick<Common_Account, "client" | "kind">[],
): string | null {
  const names = accounts
    .filter(
      (account) =>
        account.kind === "subscription" && notStopped(account.client),
    )
    .map((account) => unmeasuredName(account.client));
  return names.length
    ? strings.accounts.unmeasured.zero([...new Set(names)])
    : null;
}

/**
 * A share or a maximum that does not count. The core gives a bound that is set no state only where
 * use cannot be measured.
 */
export const notCounted = (value: Common_AccountPlanGate): boolean =>
  value.kind !== "ceiling" &&
  value.kind !== "vendor_limit" &&
  value.limit_percent !== null &&
  value.gate.state === "none";

/**
 * A limit above 0 stands among these and none at 0: only then is there a limit that does not count
 * the use. A limit of 0 needs no reading and holds.
 */
export const limitLeavesOut = (
  limits: readonly (number | null | undefined)[],
): boolean => !limits.includes(0) && limits.some((limit) => (limit ?? 0) > 0);

/** The line under a project's limit about the accounts it does not count; else null. */
export function leftOutNote(
  accounts: readonly Pick<Common_Account, "client" | "kind" | "label">[],
  limit: number | null | undefined,
): string | null {
  const names = limitLeavesOut([limit])
    ? accounts.filter(unmeasured).map((account) => account.label)
    : [];
  return names.length
    ? strings.accounts.unmeasured.leftOut(names.join(", "))
    : null;
}

/** The same on an account's own row, for the shares it has; else null. */
export function rowNote(
  account: Pick<Common_Account, "client" | "kind"> | undefined,
  limits: readonly (number | null | undefined)[],
): string | null {
  return unmeasured(account) && limitLeavesOut(limits)
    ? strings.accounts.unmeasured.row
    : null;
}

/**
 * The refusal for a share or a ceiling on an account whose limits cannot be asked, with what the
 * person can do (accounts.md 6.4).
 */
export function refusedUnasked(
  code: string,
  details: Record<string, unknown>,
): string | undefined {
  if (code !== "account_unusable" || details.unaskable !== true)
    return undefined;
  const words = strings.accounts.unasked;
  if (details.reason === "share_unknown") return words.share;
  return details.reason === "ceiling_unknown" ? words.ceiling : undefined;
}

/** The line of a refusal about a ceiling that nothing can check; else undefined. */
export function refusedCeiling(
  code: string,
  details: Record<string, unknown>,
  accounts: readonly Common_Account[],
): string | undefined {
  if (code !== "account_unusable" || details.reason !== "ceiling_unknown")
    return undefined;
  const account = accounts.find((each) => each.id === details.account_id);
  if (!account || !unmeasured(account)) return undefined;
  const percent =
    typeof details.limit_percent === "number"
      ? details.limit_percent
      : account.limit_ceiling_percent;
  return percent
    ? strings.accounts.unmeasured.refused(
        percent,
        unmeasuredName(account.client),
      )
    : undefined;
}
