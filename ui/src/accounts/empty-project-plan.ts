import type { Result } from "../ipc/wire";
import type { Common_Account } from "../ipc/wire.generated";
import { strings } from "../strings";

export const emptyProjectPlanText = () =>
  strings.accounts.plan.noProjectAccount;

type Plan = NonNullable<Result<"account.plan.get">["plan"]>;
type Account = Pick<Common_Account, "id" | "kind">;

/**
 * The accounts that the plan holds. Beside «all» the core names those of the moment, and one that is
 * connected later joins without an event about the project.
 */
export const planAccountIds = (
  plan: Plan,
  accounts: readonly Account[],
): string[] => [
  ...[...plan.allowed, ...plan.overflow].map(({ account_id }) => account_id),
  ...(plan.accounts === "all"
    ? accounts.filter(({ kind }) => kind === "subscription").map(({ id }) => id)
    : []),
];

export function planHasNoAccounts(
  plan: Plan,
  accounts: readonly Account[],
): boolean {
  const held = new Set(planAccountIds(plan, accounts));
  return !accounts.some(({ id }) => held.has(id));
}

export function projectPlanHasNoAccounts(
  saved: Pick<Result<"account.plan.get">, "mode" | "plan"> | undefined,
  accounts: readonly Account[],
): boolean {
  return (
    saved?.mode === "managed" &&
    saved.plan != null &&
    planHasNoAccounts(saved.plan, accounts)
  );
}
