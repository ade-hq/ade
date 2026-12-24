// The account's folder as a page shows it (accounts.md 1.3): why nothing can
// start on it, or null while the core uses it.
import type { Common_Account } from "../ipc/wire.generated";

export type RefusedHome = "missing" | "not_a_directory" | "changed";

/** An older core reports no `changed`, and such a folder reads as usable. */
export function refusedHome(
  account: Pick<Common_Account, "home">,
): RefusedHome | null {
  const { state, changed } = account.home;
  if (state !== "ok") return state;
  return changed ? "changed" : null;
}
