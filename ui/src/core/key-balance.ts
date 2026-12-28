import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";

export function keyBilling(client: Common_Terminal["agent"]) {
  return client?.client === "codex"
    ? {
        vendor: "OpenAI",
        href: "https://platform.openai.com/settings/organization/billing/overview",
      }
    : {
        vendor: "Anthropic",
        href: "https://platform.claude.com/spending/billing",
      };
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
