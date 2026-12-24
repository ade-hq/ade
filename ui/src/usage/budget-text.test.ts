// A project's spend cap on the limits page (ADE-703). The digits come from ISO
// 4217, as the cap is stored: an engine's own table gives IDR and IQD none, and
// the cap then reads a hundred or a thousand times too large.
import { flush } from "solid-js";
import { afterEach, expect, it } from "vitest";
import { language, setLanguage, type Language } from "../strings";
import { budgetText } from "./LimitsView";

/** Solid applies a write at its next flush; the window reaches it by itself. */
function use(chosen: Language) {
  setLanguage(chosen);
  flush();
}

const before = language();
afterEach(() => use(before));

it.each([
  ["IDR", "12.50", "12,50"],
  ["IQD", "1.250", "1,250"],
  ["USD", "12.50", "12,50"],
  ["JPY", "1,250", "1 250"],
])(
  "shows 1250 smallest units of %s with its own digits",
  (currency, en, ru) => {
    // The first number of the line; the sign and its place are the engine's.
    const amount = (chosen: Language) => {
      use(chosen);
      const line = budgetText({
        amount_minor: 1250,
        currency,
        period: "month",
      });
      return /\d[\d.,\s]*\d/.exec(line)?.[0].replace(/\s/g, " ");
    };
    expect(amount("en")).toBe(en);
    expect(amount("ru")).toBe(ru);
  },
);
