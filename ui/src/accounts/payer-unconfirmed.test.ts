// What a person reads of an account whose stored token no settings name (ADE-1065): the reason of the
// account itself, not only that the plan has nobody (docs/contracts/accounts.md 1.4).
import { flush } from "solid-js";
import { afterEach, expect, test } from "vitest";
import { language, languages, setLanguage, type Language } from "../strings";
import { accountPlanReason } from "./AccountPlanStatus";

function use(chosen: Language) {
  setLanguage(chosen);
  flush();
}

const before = language();
afterEach(() => use(before));

test("an account whose payer is not confirmed says so in place of the plan's bare reason", () => {
  const said = {
    ru: "Не подтверждена работа по подписке",
    en: "Subscription route unverified",
  };
  for (const chosen of languages) {
    use(chosen);
    const reason = accountPlanReason("billing_unverified", "claude_code");
    expect(reason).toBe(said[chosen]);
    expect(reason).not.toBe(
      accountPlanReason("no_eligible_option", "claude_code"),
    );
  }
});
