import type {
  Common_Account,
  Common_AccountGateStop,
  Common_AccountLimitGate,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { shareWindowName } from "../usage/texts";
import { standingCeiling } from "./unmeasured";

const text = strings.accounts.gate;

/**
 * The account's ceiling, the use against it, or why it holds new sessions.
 */
export function ceilingText(account: Common_Account, label = false): string {
  const limit = account.limit_ceiling_percent;
  if (limit == null) return strings.accounts.ceiling.none;
  const standing = standingCeiling(account);
  if (standing !== null && account.ceiling?.state !== "at")
    return strings.accounts.unmeasured.ceiling(standing);
  return (
    gateLine("ceiling", limit, account.ceiling) ??
    (label ? strings.quota.ceiling(limit) : strings.percentOf(limit))
  );
}

/**
 * A gate's line: «Потолок 90% достигнут, сброс в 14:00» when it holds,
 * the use against the limit when under it, nothing without a limit.
 */
export function gateLine(
  kind: "ceiling" | "share",
  limit: number | null | undefined,
  gate: Common_AccountLimitGate | null | undefined,
  /** The account is one whose use is never measured. */
  never = false,
): string | null {
  if (limit == null || !gate || gate.state === "none") return null;
  if (gate.state === "unknown" && kind === "ceiling" && never)
    return strings.accounts.unmeasured.ceiling(limit);
  if (gate.state === "at")
    return kind === "ceiling"
      ? text.ceilingReached(limit, gate.resets_at)
      : text.shareReached(limit, gate.resets_at);
  if (gate.state === "unknown")
    return kind === "ceiling"
      ? text.ceilingUnknown(limit)
      : text.shareUnknown(limit);
  if (kind !== "ceiling") return null;
  return gate.percent === null
    ? text.ceilingUnread(limit)
    : text.ceilingUsed(limit, gate.percent);
}

/** A project's share of one account, as Settings lists it. */
export function shareText(
  limit: number | null | undefined,
  gate: Common_AccountLimitGate,
): string | null {
  if (limit == null) return null;
  const line = gateLine("share", limit, gate);
  if (line) return line;
  // A share that is set has no state only where use cannot be measured.
  if (gate.state === "none") return strings.accounts.unmeasured.notCounted;
  return gate.percent == null
    ? text.unknown
    : text.used(gate.percent, limit, shareWindowName(gate.window));
}

/** A gate on a role's account as the role header reads it. */
export type RoleGate = {
  kind: "ceiling" | "share";
  limit: number | null | undefined;
  gate: Common_AccountLimitGate | null | undefined;
  /** The account is one whose use is never measured. */
  never?: boolean;
};

/** A reset time that has passed by `now` (ms): the window restarted. */
function passed(resetsAt: string | null | undefined, now: number): boolean {
  return resetsAt != null && Date.parse(resetsAt) <= now;
}

/** Whether the header shows the stop that the core recorded: until its window resets. */
export function stopShown(
  stop: Common_AccountGateStop | undefined,
  now: number,
): boolean {
  return !!stop && !passed(stop.resets_at, now);
}

/** A reached gate whose window has not reset by `now`. */
function holds(gate: RoleGate, now: number): boolean {
  return gate.gate?.state === "at" && !passed(gate.gate.resets_at, now);
}

/**
 * What is known of the end of the subscription limit that stopped the agent,
 * where only the person can start it: room was read since, or no more than the
 * time of the reset has passed (core-ipc.md, `limit_room`).
 */
export function limitOverLine(
  stop: Common_AccountGateStop | undefined,
  now: number,
  goesOn: boolean | undefined,
  room: boolean | undefined,
): string | null {
  if (stop?.gate !== "vendor_limit" || goesOn !== false) return null;
  if (room) return text.limitHasReset;
  return passed(stop.resets_at, now) ? text.resetTimePassed : null;
}

/**
 * The reason a role header shows (accounts.md 4.4): the stop the core
 * recorded, until its window resets; otherwise the gate that stops the role at
 * the end of its turn, the first reached one as the core picks it; otherwise
 * one the reading cannot tell, which holds new starts.
 */
export function roleGateLine(
  stop: Common_AccountGateStop | undefined,
  gates: RoleGate[],
  now: number,
  goesOn?: boolean,
  ownAccount?: string | null,
): string | null {
  if (stop && stopShown(stop, now)) {
    if (stop.gate === "overflow_maximum")
      return text.overflowExceeded(stop.limit_percent, stop.resets_at);
    if (stop.gate === "vendor_limit") {
      const reason = text.vendorLimitReached(stop.resets_at);
      if (goesOn !== false)
        return ownAccount
          ? strings.terminal.role.limitLine(ownAccount, stop.resets_at)
          : reason;
      return `${reason}. ${stop.resets_at ? text.startAfterReset : text.startWhenLimitFree}`;
    }
    if (stop.gate === "start_bound") {
      const reason = text.startBoundReached(
        stop.percent ?? stop.limit_percent,
        stop.resets_at,
      );
      if (goesOn !== false) return reason;
      return `${reason}. ${stop.resets_at ? text.startAfterReset : text.startWhenLimitFree}`;
    }
    return gateLine(
      stop.gate === "ceiling" ? "ceiling" : "share",
      stop.limit_percent,
      {
        state: "at",
        percent: stop.percent,
        window: stop.window,
        resets_at: stop.resets_at,
      },
    );
  }
  const shown =
    gates.find((gate) => holds(gate, now)) ??
    gates.find((gate) => gate.gate?.state === "unknown");
  return shown
    ? gateLine(shown.kind, shown.limit, shown.gate, shown.never)
    : null;
}

/**
 * The header's line while the stop waits for a command of the agent's own
 * (accounts.md 4.4): the reason, then when the stop comes at the latest.
 */
export function commandWaitLine(
  reason: string | null,
  until: string | undefined,
  now: number,
): string | null {
  if (until == null || passed(until, now)) return reason;
  const waits = text.waitsForCommand(until);
  return reason ? `${reason}. ${waits}` : waits;
}

/** When the reason the header shows lifts next, in ms; null when none will. */
export function nextGateReset(
  stop: Common_AccountGateStop | undefined,
  gates: RoleGate[],
  now: number,
): number | null {
  const resets = [
    stop?.resets_at,
    ...gates
      .filter((gate) => gate.gate?.state === "at")
      .map((gate) => gate.gate?.resets_at),
  ]
    .filter((reset): reset is string => reset != null)
    .map((reset) => Date.parse(reset))
    .filter((at) => at > now);
  return resets.length ? Math.min(...resets) : null;
}
