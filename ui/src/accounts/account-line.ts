import type { Common_AccountSpendCap } from "../ipc/wire.generated";
import { catalogs, type Language } from "../strings";
import { amountText } from "./spend-amount";

/**
 * What the project settings say under an account's name: «Потолок подписки
 * 50 % · бюджет 12,50 USD в месяц». `ceiling` is undefined for an account
 * that is no subscription; null when there is nothing to say.
 */
export function accountLine(
  ceiling: number | null | undefined,
  cap: Common_AccountSpendCap | null | undefined,
  language: Language,
): string | null {
  const { accounts, percentOf } = catalogs[language];
  const parts: string[] = [];
  if (ceiling === null) parts.push(accounts.ceiling.none);
  else if (ceiling !== undefined)
    parts.push(`${accounts.ceiling.title} ${percentOf(ceiling)}`);
  if (cap)
    parts.push(
      accounts.project.capSummary(
        amountText(cap.amount_minor, cap.currency, language),
        cap.currency,
        accounts.project.periods[cap.period],
      ),
    );
  // The dot ends a line that breaks and never starts one.
  const line = parts.join("\u00a0· ");
  return line ? line.charAt(0).toUpperCase() + line.slice(1) : null;
}
