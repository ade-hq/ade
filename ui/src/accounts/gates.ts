import type {
  Common_Account,
  Common_AccountGateStop,
  Common_AccountLimitGate,
  Common_AccountPlanGate,
} from "../ipc/wire.generated";
import { strings } from "../strings";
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
): string {
  const line = gateLine("share", limit, gate);
  if (line) return line;
  // A share that is set has no state only where use cannot be measured.
  if (limit != null && gate.state === "none")
    return strings.accounts.unmeasured.notCounted;
  return gate.percent == null
    ? text.unknown
    : text.used(gate.percent, limit ?? null);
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

/** The kinds of bound that a person sets, by the words for them. */
type Bound = "ceiling" | "share" | "overflow";
const bounds: Partial<Record<Common_AccountPlanGate["kind"], Bound>> = {
  ceiling: "ceiling",
  project_share: "share",
  five_hour_share: "share",
  overflow_maximum: "overflow",
};

type ReachedBound = {
  kind: Bound;
  limit: number;
  resetsAt: string | null | undefined;
};

/** The ceiling and the project's share, where they hold the account by `now`. */
function gateBounds(gates: RoleGate[], now: number): ReachedBound[] {
  return gates.flatMap((one) =>
    one.limit != null && holds(one, now)
      ? [{ kind: one.kind, limit: one.limit, resetsAt: one.gate?.resets_at }]
      : [],
  );
}

/** The bounds of the project's plan that hold the account by `now`. */
function planBounds(
  gates: Common_AccountPlanGate[],
  now: number,
): ReachedBound[] {
  return gates.flatMap(({ kind, limit_percent, gate }) => {
    const bound = bounds[kind];
    return bound &&
      limit_percent !== null &&
      gate.state === "at" &&
      !passed(gate.resets_at, now)
      ? [{ kind: bound, limit: limit_percent, resetsAt: gate.resets_at }]
      : [];
  });
}

/** A bound of nothing lets no agent start, and no reset ends that. */
const ofNothing = ({ kind, limit }: ReachedBound) =>
  limit === 0 && kind !== "overflow";

/** The bound that holds the account longest: a start before its end is refused. */
function longest(held: ReachedBound[]): ReachedBound | undefined {
  const end = (bound: ReachedBound) =>
    ofNothing(bound)
      ? Infinity
      : bound.resetsAt
        ? Date.parse(bound.resetsAt)
        : Number.MAX_VALUE;
  return held.reduce<ReachedBound | undefined>(
    (last, bound) => (last && end(last) >= end(bound) ? last : bound),
    undefined,
  );
}

/**
 * What the person does before or beside a start: `signIn`, sign in to the
 * account; `change`, raise or remove this bound. No `line`: another one speaks
 * of the subscription's limit.
 */
export type OwnStart = {
  line: string | null;
  signIn: boolean;
  change?: Bound;
};

/** A bound that holds the account, and what the person does about it. */
function boundHolds(bound: ReachedBound): OwnStart {
  const { kind, limit, resetsAt } = bound;
  if (kind !== "overflow" && ofNothing(bound))
    return { line: text.nothingStarts[kind], signIn: false, change: kind };
  const reset = resetsAt ?? null;
  const reached = {
    ceiling: text.ceilingReached,
    share: text.shareReached,
    overflow: text.overflowExceeded,
  }[kind](limit, reset);
  return reset
    ? { line: `${reached}. ${text.startAfterReset}`, signIn: false }
    : {
        line: `${reached}. ${text.raiseAndStart[kind]}`,
        signIn: false,
        change: kind,
      };
}

/** What the tab of a stopped agent knows of its stop and its account. */
export type StopFacts = {
  stop: Common_AccountGateStop | undefined;
  now: number;
  /** `limit_goes_on`, `limit_room` and `bound_lifted` of the tab. */
  goesOn: boolean | undefined;
  room: boolean | undefined;
  lifted: boolean | undefined;
  /** The account's ceiling and the project's share, and the bounds of its plan. */
  gates: RoleGate[];
  plan: Common_AccountPlanGate[];
  /** All of them are of now. Without that nobody knows whether a start is refused. */
  known: boolean;
  /** The subscription's own limit refuses a start now, and another line says so. */
  full: boolean;
  signedOut: boolean;
};

/**
 * What the person has to do where nothing else starts the agent that adehq
 * stopped at a limit or a bound (core-ipc.md, `limit_goes_on`). A bound that
 * holds the account now comes first, since the start is refused there; the
 * recorded stop speaks where nothing newer is known of its bound. While a bound
 * is not read or its use is unknown, no line says when to start: that bound may
 * refuse the start too.
 * Null where `roleGateLine` has the words.
 */
export function ownStartLine(facts: StopFacts): OwnStart | null {
  const { stop, now, goesOn, room, lifted, full, signedOut } = facts;
  if (!stop || goesOn !== false) return null;
  const starts = (line: string) =>
    signedOut
      ? { line: text.signInAndStart, signIn: true }
      : { line, signIn: false };
  const kind = bounds[stop.gate];
  if (!kind) {
    const line = full ? null : limitOverLine(stop, now, goesOn, room);
    return line === null ? null : starts(line);
  }
  const limit = stop.limit_percent;
  const present = [
    ...gateBounds(facts.gates, now),
    ...planBounds(facts.plan, now),
  ];
  const over = room || lifted || passed(stop.resets_at, now);
  if (!over && !present.some((bound) => bound.kind === kind))
    present.push({ kind, limit, resetsAt: stop.resets_at });
  // A sign-out takes the numbers away, so an unknown bound is not the reason then.
  const unknown = signedOut
    ? undefined
    : facts.gates.find((gate) => gate.gate?.state === "unknown");
  const planUnknown =
    !signedOut &&
    facts.plan.some(
      (one) =>
        bounds[one.kind] &&
        one.limit_percent !== null &&
        one.gate.state === "unknown",
    );
  const unsure = !facts.known || !!unknown || planUnknown;
  const stopped = { line: text.boundStopped[kind](limit), signIn: false };
  const holding = longest(present);
  if (holding) {
    const own = boundHolds(holding);
    // A bound to change comes before any start, and its change is read anew.
    return unsure && !own.change ? stopped : own;
  }
  if (full) return { line: null, signIn: false };
  if (unknown)
    return {
      line: gateLine(unknown.kind, unknown.limit, unknown.gate, unknown.never),
      signIn: false,
    };
  if (unsure) return stopped;
  const words = lifted
    ? text.boundLifted
    : room
      ? text.boundHasRoom
      : text.boundTimePassed;
  return starts(words[kind](limit));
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
): string | null {
  if (stop && stopShown(stop, now)) {
    if (stop.gate === "overflow_maximum")
      return text.overflowExceeded(stop.limit_percent, stop.resets_at);
    if (stop.gate === "vendor_limit") {
      const reason = text.vendorLimitReached(stop.resets_at);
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
