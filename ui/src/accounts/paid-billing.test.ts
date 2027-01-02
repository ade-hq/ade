import { expect, test } from "vitest";
import { paidBilling, usesPaidBilling } from "./paid-billing";

test.each([
  ["claude_code", "api_key", "expired", "paid"],
  ["claude_code", "api_key_helper", "signed_in", "paid"],
  ["claude_code", "third_party", "signed_in", "paid"],
  ["codex", "apiKey", "expired", "paid"],
  ["claude_code", "claude.ai", "signed_in", undefined],
  ["claude_code", "oauth_token", "signed_in", undefined],
  ["codex", "chatgpt", "signed_in", undefined],
  ["codex", "none", "unknown", undefined],
  ["codex", "apiKey", "signed_out", undefined],
  ["claude_code", null, "signed_out", undefined],
  ["claude_code", "future_method", "signed_in", "unknown"],
  ["codex", "future_method", "signed_in", "unknown"],
  ["codex", null, "unknown", "unknown"],
  ["open_code2", "api_key", "signed_in", undefined],
  ["qwen_code", null, "unknown", undefined],
] as const)(
  "%s with %s sign-in and state %s",
  (client, method, state, expected) => {
    const account = {
      client,
      kind: "subscription" as const,
      sign_in: { method, state },
    };
    expect(paidBilling(account)).toBe(expected);
    expect(usesPaidBilling(account)).toBe(expected === "paid");
  },
);

test.each(["api_key", "prepaid"] as const)(
  "%s has paid billing by kind",
  (kind) => {
    expect(
      usesPaidBilling({
        client: "open_code2",
        kind,
        sign_in: { method: null, state: "signed_out" },
      }),
    ).toBe(true);
  },
);
