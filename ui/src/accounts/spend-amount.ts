// A spend cap is stored in the smallest units of its currency (accounts.md 3.4);
// a person types and reads an ordinary amount.
import type { Language } from "../strings";

// ISO 4217, as the contract stores it. An engine's own table can differ: V8 gives
// IDR and PKR no small units, and a cap would read a hundred times too large.
const digitsByCurrency = new Map<string, number>(
  (
    [
      [
        0,
        "BIF CLP DJF GNF ISK JPY KMF KRW PYG RWF UGX UYI VND VUV XAF XOF XPF",
      ],
      [3, "BHD IQD JOD KWD LYD OMR TND"],
      [4, "CLF UYW"],
    ] as const
  ).flatMap(([digits, codes]) =>
    codes.split(" ").map((code) => [code, digits] as const),
  ),
);

/** How many digits an amount in `currency` has after the separator. */
export function currencyDigits(currency: string): number {
  return digitsByCurrency.get(currency) ?? 2;
}

export type AmountReading =
  | { minor: number }
  | { problem: "format" | "zero" | "digits" | "large" }
  /** Nothing is typed yet, or the currency that decides is not. */
  | { problem: null };

/** The typed amount in smallest units, or why it cannot be stored exactly. */
export function readAmount(typed: string, currency: string): AmountReading {
  const value = typed.trim();
  if (value === "") return { problem: null };
  const [, whole, fraction = ""] = /^(\d+)(?:[.,](\d*))?$/.exec(value) ?? [];
  if (whole === undefined) return { problem: "format" };
  if (/^0*$/.test(whole + fraction)) return { problem: "zero" };
  if (!/^[A-Z]{3}$/.test(currency)) return { problem: null };
  const digits = currencyDigits(currency);
  // «12,500» may be meant as twelve thousand, so zeros do not pass either.
  if (fraction.length > digits) return { problem: "digits" };
  const minor = BigInt(whole + fraction.padEnd(digits, "0"));
  return minor > BigInt(Number.MAX_SAFE_INTEGER)
    ? { problem: "large" }
    : { minor: Number(minor) };
}

/** Stored units as the amount a person types: «12,50», "12.50". */
export function amountText(
  minor: number,
  currency: string,
  language: Language,
): string {
  const digits = currencyDigits(currency);
  const units = String(minor).padStart(digits + 1, "0");
  if (digits === 0) return units;
  const separator = language === "ru" ? "," : ".";
  return `${units.slice(0, -digits)}${separator}${units.slice(-digits)}`;
}
