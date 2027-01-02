// A dispatch that waits for room on its agent's account (tasks.md 2.2): the
// queue keeps the refusal of the start, and the page says what ends the wait.
import { accountNamed } from "../core/comes-back";
import type { Common_TaskQueuedDispatch } from "../ipc/wire.generated";
import { strings } from "../strings";

type Dispatch = Pick<Common_TaskQueuedDispatch, "state" | "reason" | "error">;

export function waitingForPlan(dispatch: Dispatch): boolean {
  return (
    dispatch.state === "queued" &&
    !dispatch.reason &&
    dispatch.error?.code === "account_unusable" &&
    dispatch.error.details.reason === "outside_plan"
  );
}

/**
 * Nothing for a dispatch that waits for something else, or no longer waits. The
 * core gives a wait for room no `reason` of the queue: with one, such as a
 * person's stop of the agent, that is what the dispatch waits for, whatever
 * refusal stands beside it.
 */
export function waitingLetter(
  dispatch: Dispatch,
  autoMove?: boolean,
): string | undefined {
  if (dispatch.state !== "queued" || !dispatch.error) return undefined;
  const { reason, account_id, resets_at, unaskable, internal_failures } =
    dispatch.error.details;
  const words = strings.waiting.letter;
  if (
    dispatch.reason !== "stopped_by_person" &&
    dispatch.error.code === "internal" &&
    (internal_failures === 1 || internal_failures === 2)
  )
    return words.internal;
  if (dispatch.reason) return undefined;
  if (waitingForPlan(dispatch) && autoMove !== undefined)
    return autoMove ? words.planMoves : words.planWaits;
  // Work that no person gave waits below the vendor's stop as well: at the
  // start bound of the account, and at the project's own threshold.
  const near = reason === "start_bound_reached";
  const below = near || reason === "project_threshold_reached";
  if (
    !below &&
    reason !== "vendor_limit_reached" &&
    reason !== "vendor_limit_unknown"
  )
    return undefined;
  const account = accountNamed(account_id);
  if (typeof resets_at === "string" && Number.isFinite(Date.parse(resets_at))) {
    if (!below) return words.until(account, resets_at);
    return near
      ? words.nearUntil(account, resets_at)
      : words.thresholdUntil(account, resets_at);
  }
  if (unaskable === true) return words.unaskable(account);
  if (below)
    return near ? words.nearUndated(account) : words.thresholdUndated(account);
  return reason === "vendor_limit_reached"
    ? words.undated(account)
    : words.unknown(account);
}
