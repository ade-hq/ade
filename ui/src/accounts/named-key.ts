import type { Common_Account, Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import { paidBilling, usesPaidBilling } from "./paid-billing";

const text = strings.terminal.role;

/** Whether the client named the subscription at a check that is newer than `since`. */
function planSince(account: Common_Account | undefined, since: string) {
  if (account?.kind !== "subscription") return false;
  const { state, method, checked_at } = account.sign_in;
  return (
    state === "signed_in" &&
    method !== null &&
    paidBilling(account) === undefined &&
    checked_at !== null &&
    Date.parse(checked_at) > Date.parse(since)
  );
}

/** The program of a working agent names a key on an account that was given as a subscription. */
export function reportsKey(
  terminal: Pick<Common_Terminal, "state">,
  account: Common_Account | undefined,
): boolean {
  return (
    (terminal.state === "running" || terminal.state === "starting") &&
    account?.kind === "subscription" &&
    usesPaidBilling(account)
  );
}

/**
 * Why adehq did not start the agent: at a check its program had named a key. That tells of that check
 * alone. That the subscription pays again is said only by a newer one, and an account that merely
 * shows no key says nothing. `account` is the one of the held start (`key_account_id`), which is not
 * always the one that the agent worked on. After a recovery that `gaveUp` these words stand in place
 * of its reason, which asks for a press, so they say what a press can cost.
 */
export function heldByKey(
  terminal: Pick<Common_Terminal, "state"> & {
    agent?: Pick<
      NonNullable<Common_Terminal["agent"]>,
      "last_error" | "key_named_at"
    > | null;
  },
  account: Common_Account | undefined,
  gaveUp = false,
): string | undefined {
  const since = terminal.agent?.key_named_at;
  if (
    !since ||
    terminal.agent?.last_error !== "payer_key" ||
    terminal.state === "running" ||
    terminal.state === "starting"
  )
    return undefined;
  const then = text.heldByKey(since);
  if (planSince(account, since)) return `${then} ${text.planAgain}`;
  return gaveUp ? `${then} ${text.startByKey}` : then;
}
