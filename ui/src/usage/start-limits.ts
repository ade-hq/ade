import { createMemo, useContext, type Accessor } from "solid-js";
import type { Common_Account } from "../ipc/wire.generated";
import { limitRenewalLine } from "./renewal-copy";
import { UsageSourceContext } from "./usage-source";

/** The displayed quota is a copy for formatting. Start terms keep the original account. */
export function createStartLimits(
  project: Accessor<string | null>,
  shown: Accessor<readonly string[]>,
) {
  const source = useContext(UsageSourceContext);
  const watch = source?.watchLimits(() => {
    const projectId = project();
    return projectId && shown().some(Boolean)
      ? { projectId, reads: "none" }
      : null;
  });
  watch?.showAccounts?.(() => shown().filter(Boolean));
  const shownLimits = createMemo(() => {
    const result = watch?.result();
    return new Map(
      result?.visible_refresh
        ? result.accounts.map((row) => [row.account_id, row])
        : [],
    );
  });
  return {
    account(account: Common_Account): Common_Account {
      const row = shownLimits().get(account.id);
      const reading = row?.reading;
      if (
        row?.home ||
        !reading ||
        !("windows" in reading) ||
        (account.limits && account.limits.read_at >= reading.read_at)
      )
        return account;
      return {
        ...account,
        limits: {
          source: reading.source,
          read_at: reading.read_at,
          verdict: "unknown",
          windows: reading.windows,
        },
      };
    },
    note(id: string | undefined) {
      return id ? limitRenewalLine(shownLimits().get(id)) : null;
    },
  };
}
