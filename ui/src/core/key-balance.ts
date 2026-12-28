import { keyVendorInfo } from "../accounts/key-vendor";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";

export function keyBilling(client: Common_Terminal["agent"]) {
  const info =
    keyVendorInfo[client?.client === "codex" ? "codex" : "claude_code"];
  return { vendor: info.name, href: info.balance };
}

export function keyBalanceWords(
  refusal: NonNullable<Common_Terminal["key_balance_refusal"]>,
  agent: Common_Terminal["agent"],
) {
  const text = strings.terminal.role;
  return refusal.kind === "spend_limit"
    ? text.keySpendingRefused(refusal.scope)
    : text.keyBalanceRefused(keyBilling(agent).vendor);
}
