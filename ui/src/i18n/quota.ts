/** The unused part of a measured vendor window, in percentage points. */
export function quotaRemaining(used: number, reached = false): number {
  return reached ? 0 : Math.max(0, Math.min(100, 100 - used));
}

/** A vendor window warns at 30% left and is in danger at 10% left. */
export function quotaTone(remaining: number): "warn" | "danger" | undefined {
  if (remaining <= 10) return "danger";
  return remaining <= 30 ? "warn" : undefined;
}

export function createQuotaText(
  percentOf: (value: number) => string,
  words: {
    left: (amount: string) => string;
    used: (amount: string) => string;
    lessThan: (amount: string) => string;
    reached: string;
  },
) {
  function amount(remaining: number, style?: "short"): string | null {
    if (remaining <= 0) return null;
    if (remaining < 1) {
      const one = percentOf(1);
      return style === "short" ? `< ${one}` : words.lessThan(one);
    }
    return percentOf(Math.floor(remaining));
  }

  return {
    amount,
    left(remaining: number): string {
      const shown = amount(remaining);
      return shown === null ? words.reached : words.left(shown);
    },
    used: (used: number) => words.used(percentOf(used)),
  };
}
