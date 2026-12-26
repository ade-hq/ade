import type { Result } from "../ipc/wire";
import { strings } from "../strings";

export const emptyProjectPlanText = () =>
  strings.accounts.plan.noProjectAccount;

type Plan = NonNullable<Result<"account.plan.get">["plan"]>;

export function planHasNoAccounts(
  plan: Plan,
  accounts: readonly { id: string }[],
): boolean {
  const present = new Set(accounts.map(({ id }) => id));
  return [...plan.allowed, ...plan.overflow].every(
    ({ account_id }) => !present.has(account_id),
  );
}

export function projectPlanHasNoAccounts(
  saved: Pick<Result<"account.plan.get">, "mode" | "plan"> | undefined,
  accounts: readonly { id: string }[],
): boolean {
  return (
    saved?.mode === "managed" &&
    saved.plan != null &&
    planHasNoAccounts(saved.plan, accounts)
  );
}
