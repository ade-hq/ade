import type {
  Common_Account,
  Common_AccountLimitGate,
} from "../ipc/wire.generated";
import { strings } from "../strings";

const text = strings.accounts.gate;

/**
 * The ceiling as the account shows it (accounts.md 4.4): the percent alone
 * without a reading, the use against it, or why it holds new sessions.
 */
export function ceilingText(account: Common_Account): string {
  const limit = account.limit_ceiling_percent;
  if (limit == null) return strings.accounts.ceiling.none;
  return gateLine("ceiling", limit, account.ceiling) ?? `${limit}%`;
}

/**
 * A gate's line: «Потолок 90% достигнут, сброс в 14:00» when it holds,
 * the use against the limit when under it, nothing without a limit.
 */
export function gateLine(
  kind: "ceiling" | "share",
  limit: number | null | undefined,
  gate: Common_AccountLimitGate | null | undefined,
): string | null {
  if (limit == null || !gate || gate.state === "none") return null;
  if (gate.state === "at")
    return kind === "ceiling"
      ? text.ceilingReached(limit, gate.resets_at)
      : text.shareReached(limit, gate.resets_at);
  if (gate.state === "unknown")
    return kind === "ceiling"
      ? text.ceilingUnknown(limit)
      : text.shareUnknown(limit);
  return kind === "ceiling" ? text.ceilingUsed(limit, gate.percent ?? 0) : null;
}

/** A project's share of one account, as Settings lists it. */
export function shareText(
  limit: number | null | undefined,
  gate: Common_AccountLimitGate,
): string {
  const line = gateLine("share", limit, gate);
  if (line) return line;
  return gate.percent == null
    ? text.unknown
    : text.used(gate.percent, limit ?? null);
}
