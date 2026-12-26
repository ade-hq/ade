// ADE-969: an account whose client is signed in with a key was shown as a subscription that spends
// nothing past its plan, and offered as one.
import { expect, test } from "vitest";
import { moveTargets } from "../core/moves";
import { soleAccount } from "../core/replace-target";
import type { Common_Account } from "../ipc/wire.generated";
import { strings } from "../strings";
import { billingText } from "./AccountForm";

const account = (
  method: string | null,
  client: Common_Account["client"] = "codex",
) =>
  ({
    id: "one",
    client,
    kind: "subscription",
    overage: "none",
    home: { state: "ok", origin: "created" },
    sign_in: { state: "signed_in", method },
  }) as Common_Account;
const { kind, overage } = strings.accounts;

test("an account that is signed in with a key is shown as one", () => {
  const said = (one: Common_Account) => billingText(one);
  for (const method of ["apiKey", "amazonBedrock", "a way of tomorrow"])
    expect(said(account(method)), method).toBe(kind.api_key);
  for (const method of ["api_key", "api_key_helper", "third_party"])
    expect(said(account(method, "claude_code")), method).toBe(kind.api_key);
  const plan = `${kind.subscription}, ${overage.none}`;
  for (const method of ["chatgpt", "none", null])
    expect(said(account(method)), String(method)).toBe(plan);
  for (const method of ["claude.ai", "oauth_token", null])
    expect(said(account(method, "claude_code")), String(method)).toBe(plan);
  expect(said(account(null, "qwen_code"))).toBe(plan);
});

test("nothing offers it by itself as free of extra charges", () => {
  const [plan, key] = [account("chatgpt"), account("apiKey")];
  expect(soleAccount([plan], [plan])).toBe(plan);
  expect(soleAccount([key], [key])).toBeUndefined();
  expect(moveTargets([plan], undefined)).toEqual([plan]);
  expect(moveTargets([key], undefined)).toEqual([]);
});
