// Which clients a person can start an agent on: one rule for every form that asks (ADE-572).
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountClientInfo,
} from "../ipc/wire.generated";

type Found = Pick<
  Common_AccountClientInfo,
  "client" | "installed" | "launch_available"
>;

/**
 * `needsAccount`: in the list, so nobody thinks that adehq lacks the client; only a form whose
 * answer can wait for an account lets it be chosen.
 * `none`: this computer cannot start it.
 */
export type ClientOffer = "open" | "needsAccount" | "none";

/**
 * adehq starts OpenCode only in an account of its own, every other client also in the person's own
 * folder. `found` is the core's detection; until it is read only an account speaks for OpenCode.
 */
export function clientOffer(
  client: Common_AccountClient,
  accounts: readonly Pick<Common_Account, "client">[],
  found: readonly Found[] | undefined,
): ClientOffer {
  if (client !== "open_code2") return "open";
  const info = found?.find((entry) => entry.client === client);
  if (info?.launch_available === false) return "none";
  if (accounts.some((account) => account.client === client)) return "open";
  if (!info) return "none";
  return info.installed ? "needsAccount" : "open";
}
