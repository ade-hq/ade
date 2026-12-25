import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";

/**
 * With which account the core made an agent go on from its limit, until that
 * limit resets. Nothing while an account of the two has no name here.
 */
export function goesOnLine(
  terminal: Common_Terminal,
  label: (accountId: string) => string | undefined,
  at: number,
): string | undefined {
  const moved = terminal.limit_move;
  if (!moved || Date.parse(moved.resets_at) <= at - 864e5) return undefined;
  const current = terminal.accounts?.find(
    ({ client }) => client === terminal.agent?.client,
  );
  const from = label(moved.from_account_id);
  const to = current && label(current.account_id);
  return from && to
    ? strings.overview.limits.goesOn(terminal.title, from, to)
    : undefined;
}
