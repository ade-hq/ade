// The accounts screen's own lines for the core's refusals (accounts.md 6.4).
import type { ErrorTexts } from "../core/errors";
import { CoreError } from "../ipc/client";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { agentPrograms, agents } from "../terminal/agents";
import { strings } from "../strings";

const text = strings.accounts;

export const accountErrorText: ErrorTexts = (code, details) => {
  if (code === "invalid_argument" && details.reason === "home_fixed")
    return text.errors.home_fixed;
  if (code === "conflict" && details.state === "in_use")
    return text.errors.in_use;
  return text.errors[code];
};

/** What fixes an account that cannot start, when one step does. */
export interface UnusableFix {
  label: string;
  /** The vendor's install page; without it the fix is in the account's form. */
  href?: string;
}

export function unusableFix(
  error: unknown,
  client: Common_AccountClient,
): UnusableFix | null {
  if (!(error instanceof CoreError) || error.code !== "account_unusable")
    return null;
  const fix = strings.core.unusableFix;
  switch (error.payload.details.reason) {
    case "client_not_installed": {
      const program = agentPrograms.find(
        (candidate) => agents[candidate].client === client,
      );
      return program
        ? { label: fix.install, href: agents[program].install }
        : null;
    }
    case "home_missing":
      return { label: fix.home };
    default:
      return null;
  }
}
