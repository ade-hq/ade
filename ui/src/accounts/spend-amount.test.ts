// The amount of a project's spend cap (ADE-549). A wrong reading stores a cap a
// hundred times too large or too small.
import { expect, it } from "vitest";
import { catalogs } from "../strings";
import { amountText, readAmount } from "./spend-amount";

const largest = Number.MAX_SAFE_INTEGER;

it.each([
  ["12,50", "USD", 1250],
  ["12.50", "USD", 1250],
  ["12,5", "USD", 1250],
  ["12", "USD", 1200],
  [" 0,01 ", "USD", 1],
  ["1250", "JPY", 1250],
  ["1,250", "KWD", 1250],
  ["0.001", "KWD", 1],
  ["12,50", "IDR", 1250],
  ["90071992547409,91", "USD", largest],
  [String(largest), "JPY", largest],
])("stores %s %s as %d", (typed, currency, minor) => {
  expect(readAmount(typed, currency)).toEqual({ minor });
});

it.each([
  ["", "USD", null],
  ["12,50", "US", null],
  ["0", "USD", "zero"],
  ["0,00", "USD", "zero"],
  ["12,505", "USD", "digits"],
  ["12,500", "USD", "digits"],
  ["12,5", "JPY", "digits"],
  ["1,2505", "KWD", "digits"],
  ["90071992547409,92", "USD", "large"],
  ["9".repeat(400), "USD", "large"],
  ["1 250,50", "USD", "format"],
  ["1,250.50", "USD", "format"],
  ["-5", "USD", "format"],
  ["1e3", "USD", "format"],
] as const)("does not store %s %s", (typed, currency, problem) => {
  expect(readAmount(typed, currency)).toEqual({ problem });
});

it.each([
  [1250, "USD", "12,50", "12.50"],
  [1, "USD", "0,01", "0.01"],
  [1250, "JPY", "1250", "1250"],
  [1250, "KWD", "1,250", "1.250"],
  [1, "KWD", "0,001", "0.001"],
  [largest, "USD", "90071992547409,91", "90071992547409.91"],
])("shows %d %s and reads it back", (minor, currency, ru, en) => {
  expect(amountText(minor, currency, "ru")).toBe(ru);
  expect(amountText(minor, currency, "en")).toBe(en);
  expect(readAmount(ru, currency)).toEqual({ minor });
  expect(readAmount(en, currency)).toEqual({ minor });
});

it("shows the ordinary amount in the cap's line", () => {
  const line = (language: "ru" | "en") => {
    const { capSummary, periods } = catalogs[language].accounts.project;
    return capSummary(
      amountText(1250, "USD", language),
      "USD",
      periods.month,
    ).replaceAll("\u00a0", " ");
  };
  expect(line("ru")).toBe("Предел расходов · 12,50 USD в месяц");
  expect(line("en")).toBe("Spend cap · 12.50 USD per month");
});
