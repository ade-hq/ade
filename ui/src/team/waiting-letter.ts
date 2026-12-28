// A dispatch that waits for room on its agent's account (tasks.md 2.2): the
// queue keeps the refusal of the start, and the page says what ends the wait.
import { accountNamed } from "../core/comes-back";
import type { Common_TaskQueuedDispatch } from "../ipc/wire.generated";
import { strings } from "../strings";

/** Nothing for a dispatch that waits for something else, or no longer waits. */
export function waitingLetter(
  dispatch: Pick<Common_TaskQueuedDispatch, "state" | "error">,
): string | undefined {
  if (dispatch.state !== "queued" || !dispatch.error) return undefined;
  const { reason, account_id, resets_at, unaskable } = dispatch.error.details;
  const words = strings.waiting.letter;
  const account = accountNamed(account_id);
  if (typeof resets_at === "string" && Number.isFinite(Date.parse(resets_at)))
    return words.until(account, resets_at);
  if (unaskable === true) return words.unaskable(account);
  return reason === "vendor_limit_reached"
    ? words.undated(account)
    : words.unknown(account);
}
