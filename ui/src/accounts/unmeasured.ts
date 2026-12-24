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

/** A running agent of such a client is not stopped at a limit. Antigravity until ADE-733. */
export const notStopped = (client: Common_AccountClient): boolean =>
  !clientFacts[client].useMeasured || client === "antigravity";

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
