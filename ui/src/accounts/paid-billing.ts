import type { Common_Account } from "../ipc/wire.generated";

type BillingAccount = Pick<Common_Account, "client" | "kind"> & {
  sign_in: Pick<Common_Account["sign_in"], "state" | "method">;
};

/** An API key explicitly reported by Codex. Other paid routes can lack a plan too. */
export function isCodexApiKey(account: BillingAccount): boolean {
  return (
    account.client === "codex" &&
    account.sign_in.state === "signed_in" &&
    account.sign_in.method === "apiKey"
  );
}

/** What the record says about billing by use. Subscription overage is separate. */
export function paidBilling(
  account: BillingAccount,
): "paid" | "unknown" | undefined {
  if (account.kind === "api_key" || account.kind === "prepaid") return "paid";
  const { state, method } = account.sign_in;
  if (state === "signed_out" || method === "none") return;
  if (account.client === "codex") {
    if (method === "chatgpt") return;
    return method === "apiKey" ? "paid" : "unknown";
  }
  if (account.client === "claude_code") {
    if (method === "claude.ai" || method === "oauth_token") return;
    return method === "api_key" ||
      method === "api_key_helper" ||
      method === "third_party"
      ? "paid"
      : "unknown";
  }
}

export function usesPaidBilling(account: BillingAccount): boolean {
  return paidBilling(account) === "paid";
}

export function paidDefault(
  accounts: readonly Common_Account[],
  client: Common_Account["client"],
): Common_Account | undefined {
  const current = accounts.find(
    (account) => account.client === client && account.is_default,
  );
  return current && usesPaidBilling(current) ? current : undefined;
}
