import type { Common_Account, Common_Terminal } from "../ipc/wire.generated";
import { usesPaidBilling } from "./paid-billing";

/** `last_error` of an agent that adehq did not start, since its program had named a key. */
const HELD_BY_KEY = "payer_key";

/**
 * What the tab says of a key on an account that was given as a subscription. The mark on a stopped
 * agent tells only why it was not started then. Whether a key pays now is read of the account.
 * - `reported`: the agent works, and its program names a key.
 * - `held`: it was not started for a key, and the program names one still.
 * - `held_then`: it was not started for a key, and the account shows none now.
 */
export function namedKey(
  terminal: Pick<Common_Terminal, "state"> & {
    agent?: Pick<NonNullable<Common_Terminal["agent"]>, "last_error"> | null;
  },
  account: Common_Account | undefined,
): "reported" | "held" | "held_then" | undefined {
  const paid =
    account?.kind === "subscription" ? usesPaidBilling(account) : undefined;
  if (terminal.state === "running" || terminal.state === "starting")
    return paid ? "reported" : undefined;
  if (terminal.agent?.last_error !== HELD_BY_KEY) return undefined;
  return paid ? "held" : "held_then";
}
