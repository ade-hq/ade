// Extra charges after a subscription's limit (accounts.md 1.4). adehq never picks an account that a
// person marked as able to charge: it names the account, and the person starts there or checks it.
// Nor does it pick one signed in with a token (3.4), whose reason is another one.
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountOverage,
} from "../ipc/wire.generated";
import { isFullReason } from "../core/holds";
import { strings } from "../strings";
import { clientFacts, reportedKind } from "./clients";
import { paidBilling } from "./paid-billing";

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

export const programChecksCharges = ({ client }: Common_Account) =>
  client === "claude_code" || client === "codex" || client === "antigravity";

export function lastNoWithoutCurrentAnswer(account: Common_Account) {
  const last = account.extra_charges?.last_known;
  return account.overage === "unknown" && last?.overage === "none"
    ? last
    : undefined;
}

export function programChargeLine(account: Common_Account) {
  const result = account.extra_charges;
  const words = strings.accounts.extraCharges;
  if (result?.source === "person" && account.overage === "possible") {
    return result.codex_top_up === "on" ? words.enabled : null;
  }
  const observation = result?.last_known;
  if (!observation) {
    return result?.source === "person" && account.overage === "none"
      ? words.byYourAnswer
      : null;
  }
  const at = observation.checked_at;
  const line =
    observation.overage === "none"
      ? words.checked(at)
      : observation.source === "codex_credits"
        ? words.creditsMayBeSpent(at)
        : words.checkedEnabled(at);
  return observation.check_failed ? `${line} ${words.checkFailed}` : line;
}

export function manualChargeQuestion(account: Common_Account) {
  const evidence = account.extra_charges;
  return (
    !evidence?.ask_codex_top_up &&
    evidence?.codex_top_up !== "dont_know" &&
    (!evidence?.source || evidence.source === "person")
  );
}

export function creditBalance(account: Common_Account) {
  if (account.client !== "codex") return null;
  const balance = account.limits?.codex_credits?.balance;
  return typeof balance === "number" && Number.isFinite(balance)
    ? strings.accounts.extraCharges.credits(strings.number(balance))
    : null;
}

/**
 * Signed in with a token: adehq cannot tell whose subscription it is, whatever the person has said
 * of extra charges.
 */
export const signedInByToken = ({ client, kind, sign_in }: Common_Account) =>
  client === "claude_code" &&
  kind === "subscription" &&
  sign_in.state !== "signed_out" &&
  sign_in.method === "oauth_token";

/** Whether the account still lacks payer evidence for the plan's local estimate. */
export const payerUnseen = ({
  client,
  extra_charges,
}: Pick<Common_Account, "client" | "extra_charges">) =>
  client === "antigravity"
    ? extra_charges?.source !== "person" &&
      extra_charges?.source !== "antigravity_settings"
    : !clientFacts[client].payerShown;

const canCheckCharges = (account: Common_Account) =>
  account.sign_in.state === "signed_in" &&
  !paidBilling(account) &&
  (account.client === "antigravity" || !payerUnseen(account)) &&
  !signedInByToken(account) &&
  askedAccounts([account]).length > 0;

/** A subscription whose extra charges the person can check on the account. */
export const canCheckUnknownCharges = (account: Common_Account) =>
  account.overage === "unknown" && canCheckCharges(account);

export function chargeRecheckLine(account: Common_Account) {
  const reason = account.extra_charges?.recheck_reason;
  return reason && canCheckUnknownCharges(account)
    ? strings.accounts.extraCharges.recheckReason[reason](account.label)
    : null;
}

export const formatMoveQuota = (remaining: number) =>
  strings.quota.amount(remaining) ?? strings.quota.left(remaining);

/** The core names a usable account for which the charge check is the only blocker. */
export function moveChargeCheck(
  evidence: unknown,
  accounts: readonly Common_Account[],
) {
  if (
    !evidence ||
    typeof evidence !== "object" ||
    !("charge_check" in evidence)
  )
    return undefined;
  const check = evidence.charge_check;
  if (
    !check ||
    typeof check !== "object" ||
    !("account_id" in check) ||
    !("remaining_percent" in check)
  )
    return undefined;
  const { remaining_percent: remaining } = check;
  if (typeof remaining !== "number" || !(remaining > 0 && remaining <= 100))
    return undefined;
  const account = accounts.find(({ id }) => id === check.account_id);
  if (!account || !canCheckCharges(account)) return undefined;
  const program = programChecksCharges(account);
  const answer = account.extra_charges;
  const expiredPossible =
    program &&
    account.overage === "possible" &&
    !answer?.checked_at &&
    answer?.last_known?.overage === "possible" &&
    (answer.source === "codex_credits" || answer.source === "claude_usage");
  if (account.overage !== "unknown" && !expiredPossible) return undefined;
  const last = lastNoWithoutCurrentAnswer(account);
  if (program && last && !last.check_failed) return undefined;
  const quota = formatMoveQuota(remaining);
  return {
    accountId: account.id,
    line:
      program && !answer?.ask_codex_top_up
        ? strings.core.launchAccount.moveChecksProgram(account.label, quota)
        : strings.core.launchAccount.moveNeedsChargeCheck(account.label, quota),
  };
}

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

/** The plan needs the person's answer before it may take this subscription. */
export const needsAntigravityChargeAnswer = (
  passed: readonly PassedOver[],
  client: Common_AccountClient | undefined,
  accounts: readonly Common_Account[],
) =>
  (!client || client === "antigravity") &&
  askedAccounts(accounts).some(
    (account) =>
      account.client === "antigravity" &&
      account.overage === "unknown" &&
      passed.some(
        (row) => row.account_id === account.id && row.reason === "metered",
      ),
  );

/** What the core says first of a token, by the answer on extra charges. */
const tokenReasons: readonly unknown[] = ["metered", "billing_unverified"];

/** Those of them that adehq passed over since they are signed in with a token. */
export const tokenAccounts = (
  passed: readonly PassedOver[],
  client: Common_AccountClient | undefined,
  accounts: readonly Common_Account[],
): Common_Account[] =>
  accounts.filter(
    (account) =>
      (!client || account.client === client) &&
      signedInByToken(account) &&
      passed.some(
        (row) =>
          row.account_id === account.id && tokenReasons.includes(row.reason),
      ),
  );

/** The accounts on which only the person starts, by the reason. One can have both. */
export interface LeftToPerson<T = Common_Account> {
  charged: readonly T[];
  token: readonly T[];
}

/** `undefined`: adehq leaves none to the person. */
export function leftToPerson(
  passed: readonly PassedOver[],
  client: Common_AccountClient | undefined,
  accounts: readonly Common_Account[],
): LeftToPerson | undefined {
  const charged = chargedAccounts(passed, client, accounts);
  const token = tokenAccounts(passed, client, accounts);
  return charged.length + token.length > 0 ? { charged, token } : undefined;
}

export const leftAccounts = ({ charged, token }: LeftToPerson) => [
  ...new Set([...charged, ...token]),
];

export const labelsOf = ({
  charged,
  token,
}: LeftToPerson): LeftToPerson<string> => ({
  charged: charged.map(({ label }) => label),
  token: token.map(({ label }) => label),
});

/** Why adehq does not choose them, a sentence for each sort and no full stop at the end. */
export function leftReason({ charged, token }: LeftToPerson<string>): string {
  const words = strings.accounts.extraCharges;
  return [
    ...(charged.length > 0 ? [words.leftToPerson(charged)] : []),
    ...(token.length > 0 ? [words.leftByToken(token)] : []),
  ].join(". ");
}

/** The same beside the buttons that start there. */
export function leftWithStart({
  charged,
  token,
}: LeftToPerson<string>): string {
  const words = strings.accounts.extraCharges;
  return [
    ...(charged.length > 0 ? [words.charged(charged)] : []),
    ...(token.length > 0 ? [words.byToken(token)] : []),
  ].join(" ");
}

/** Whether another account only waits for its limit. */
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
