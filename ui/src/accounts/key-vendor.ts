export const keyVendorInfo = {
  claude_code: {
    name: "Anthropic",
    keys: "https://platform.claude.com/settings/keys",
    balance: "https://platform.claude.com/spending/billing",
  },
  codex: {
    name: "OpenAI",
    keys: "https://platform.openai.com/api-keys",
    balance:
      "https://platform.openai.com/settings/organization/billing/overview",
  },
};

export type KeyClient = keyof typeof keyVendorInfo;
