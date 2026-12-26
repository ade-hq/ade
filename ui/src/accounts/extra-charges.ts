// Extra charges after a subscription's limit (accounts.md 1.4). adehq never picks an account that a
// person marked as able to charge: it names the account, and the person starts there or checks it.
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountOverage,
} from "../ipc/wire.generated";
import { isFullReason } from "../core/holds";
import { reportedKind } from "./clients";

/** The programs whose own pages say whether extra use can be charged, in the window's order. */
export const chargePages = {
  claude_code: {
    href: "https://claude.ai/settings/usage",
    label: "claude.ai/settings/usage",
  },
  codex: { href: "https://chatgpt.com", label: "chatgpt.com" },
  /** Its setting is in the program itself. */
  antigravity: null,
} as const;

export type ChargedClient = keyof typeof chargePages;
export const chargedClients: readonly ChargedClient[] = [
  "claude_code",
  "codex",
  "antigravity",
];

const canAsk = (client: Common_AccountClient): client is ChargedClient =>
  client in chargePages;

/** The accounts whose extra charges only the person can tell of. A key is always paid. */
export const askedAccounts = (accounts: readonly Common_Account[]) =>
  accounts.filter(
    (account) =>
      account.kind === "subscription" &&
      canAsk(account.client) &&
      reportedKind(account.sign_in) === "subscription",
  );

/** One account that the core passed over, with the first reason against it. */
export interface PassedOver {
  account_id?: unknown;
  reason?: unknown;
}

/**
 * The accounts of the program that adehq passed over only because they can charge extra. A paid key
 * has the same reason in the core, and is not one of them.
 */
export function chargedAccounts(
  passed: readonly PassedOver[],
  /** `undefined`: of any program, for a plan that chooses it. */
  client: Common_AccountClient | undefined,
  accounts: readonly Common_Account[],
): Common_Account[] {
  return askedAccounts(accounts).filter(
    (account) =>
      (!client || account.client === client) &&
      account.overage === "possible" &&
      passed.some(
        (row) => row.account_id === account.id && row.reason === "metered",
      ),
  );
}

/** Another account only waits for its limit: that is said too, with its time. */
export const someFull = (passed: readonly PassedOver[]) =>
  passed.some(
    ({ reason }) => typeof reason === "string" && isFullReason(reason),
  );

export type ChargeAnswers = Readonly<Record<string, Common_AccountOverage>>;

/** The answers that differ from what is saved now. */
export const changedAnswers = (
  answers: ChargeAnswers,
  accounts: readonly Common_Account[],
) =>
  accounts.flatMap((account) => {
    const overage = answers[account.id];
    return overage && overage !== account.overage
      ? [{ account_id: account.id, overage }]
      : [];
  });
