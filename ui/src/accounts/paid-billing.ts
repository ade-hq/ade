import type { Common_Account } from "../ipc/wire.generated";

/** Billing by key or prepaid credit. Subscription overage is separate. */
export function usesPaidBilling(account: Common_Account): boolean {
  if (account.kind === "api_key" || account.kind === "prepaid") return true;
  const { state, method } = account.sign_in;
  if (state !== "signed_in") return false;
  if (account.client === "codex") return method === "apiKey";
  return (
    account.client === "claude_code" &&
    (method === "api_key" ||
      method === "api_key_helper" ||
      method === "third_party")
  );
}
