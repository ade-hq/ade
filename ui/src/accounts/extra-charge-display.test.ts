import { flush } from "solid-js";
import { afterEach, beforeEach, expect, test } from "vitest";
import type {
  Common_Account,
  Common_LastKnownExtraCharges,
} from "../ipc/wire.generated";
import { language, setLanguage, strings } from "../strings";
import { programChargeLine } from "./extra-charges";

const priorLanguage = language();
const useLanguage = (value: typeof priorLanguage) => {
  setLanguage(value);
  flush();
};
beforeEach(() => useLanguage("en"));
afterEach(() => useLanguage(priorLanguage));

const checkedAt = new Date(2025, 11, 17, 14, 5).toISOString();
const account = (
  last_known?: Common_LastKnownExtraCharges,
  overage: Common_Account["overage"] = "unknown",
) =>
  ({
    client: last_known?.source === "codex_credits" ? "codex" : "claude_code",
    overage,
    extra_charges: last_known ? { last_known } : { source: "person" },
  }) as Common_Account;

test("Claude's last no includes the date and time even when its launch answer expires", () => {
  const result = programChargeLine(
    account({ source: "claude_usage", overage: "none", checked_at: checkedAt }),
  );
  expect(result).toBe(
    `No extra charges. Checked ${strings.usage.moment(checkedAt)}.`,
  );
});

test("Claude's last yes includes the date and time", () => {
  expect(
    programChargeLine(
      account(
        { source: "claude_usage", overage: "possible", checked_at: checkedAt },
        "possible",
      ),
    ),
  ).toBe(`Extra charges are on. Checked ${strings.usage.moment(checkedAt)}.`);
});

test("Codex credits say that work may spend the balance", () => {
  expect(
    programChargeLine(
      account(
        { source: "codex_credits", overage: "possible", checked_at: checkedAt },
        "possible",
      ),
    ),
  ).toBe(
    `There are credits on the balance, and work may spend them. Checked ${strings.usage.moment(checkedAt)}.`,
  );
});

test("the person's no has no checked time", () => {
  expect(programChargeLine(account(undefined, "none"))).toBe(
    "No extra charges, by your answer.",
  );
});

test("a failed check keeps the last answer and its time and says that the check failed", () => {
  expect(
    programChargeLine(
      account({
        source: "claude_usage",
        overage: "none",
        checked_at: checkedAt,
        check_failed: true,
      }),
    ),
  ).toBe(
    `No extra charges. Checked ${strings.usage.moment(checkedAt)}. It could not be checked just now.`,
  );
});

test("the Russian line distinguishes a failed check from the last answer", () => {
  useLanguage("ru");
  expect(
    programChargeLine(
      account({
        source: "claude_usage",
        overage: "possible",
        checked_at: checkedAt,
        check_failed: true,
      }),
    ),
  ).toBe(
    `Доплата включена. Проверено ${strings.usage.moment(checkedAt)}. Сейчас проверить не удалось.`,
  );
});

test.each(["en", "ru"] as const)(
  "%s puts a preposition before today's time and the date first on another day",
  (locale) => {
    useLanguage(locale);
    const today = new Date();
    today.setHours(14, 5, 0, 0);
    const isoToday = today.toISOString();
    const yesterday = new Date(today);
    yesterday.setDate(yesterday.getDate() - 1);
    const isoYesterday = yesterday.toISOString();
    const words = strings.accounts.extraCharges;
    const prefix = locale === "en" ? "Checked" : "Проверено";
    const preposition = locale === "en" ? "at " : "в\u00a0";
    for (const line of [
      words.checked,
      words.checkedEnabled,
      words.creditsMayBeSpent,
    ]) {
      expect(line(isoToday)).toContain(
        `${prefix} ${preposition}${strings.usage.moment(isoToday)}.`,
      );
      expect(line(isoYesterday)).toContain(
        `${prefix} ${strings.usage.moment(isoYesterday)}.`,
      );
    }
  },
);
