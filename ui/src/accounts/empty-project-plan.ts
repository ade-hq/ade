import type { Result } from "../ipc/wire";
import { strings } from "../strings";

export const emptyProjectPlanText = () =>
  strings.accounts.plan.noProjectAccount;

export function projectPlanHasNoAccounts(
  saved: Pick<Result<"account.plan.get">, "mode" | "plan"> | undefined,
  accounts: readonly { id: string }[],
): boolean {
  if (saved?.mode !== "managed" || !saved.plan) return false;
  const present = new Set(accounts.map(({ id }) => id));
  return [...saved.plan.allowed, ...saved.plan.overflow].every(
    ({ account_id }) => !present.has(account_id),
  );
}
