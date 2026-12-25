// The accounts screen's own lines for the core's refusals (accounts.md 6.4).
import type { ErrorTexts } from "../core/errors";
import { CoreError } from "../ipc/client";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { agentPrograms, agents } from "../terminal/agents";
import { strings } from "../strings";

const text = strings.accounts;

export const accountErrorText: ErrorTexts = (code, details) => {
  if (code === "invalid_argument" && details.reason === "not_measured")
    return text.unmeasured.notSet;
  if (code === "invalid_argument" && details.reason === "home_fixed")
    return text.errors.home_fixed;
  // A role that starts on such an account gets the same words.
  if (code === "invalid_argument" && details.reason === "own_home")
    return strings.core.unusable.own_home;
  if (code === "conflict" && details.state === "generator_changed")
    return text.generator.changed;
  if (code === "conflict" && details.state === "generator_failed")
    return text.generator.failed;
  if (code === "conflict" && details.state === "own_skills_failed")
    return text.own.copyFailed;
  if (code === "conflict" && details.state === "own_skills_no_previous")
    return text.own.noPrevious;
  if (code === "conflict" && details.state === "profile_retired")
    return text.errors.profile_retired;
  if (code === "conflict" && details.state === "in_use")
    return text.errors.in_use;
  if (code === "conflict" && details.state === "install_running")
    return text.errors.install_running;
  if (code === "conflict" && details.state === "install_elevated")
    return text.errors.install_elevated;
  if (code === "conflict" && details.state === "client_installed")
    return text.errors.client_installed;
  return text.errors[code];
};

/** The vendor's install page, when the account cannot start for want of its client. */
export function installFix(
  error: unknown,
  client: Common_AccountClient,
): { label: string; href: string } | null {
  if (
    !(error instanceof CoreError) ||
    error.code !== "account_unusable" ||
    error.payload.details.reason !== "client_not_installed"
  )
    return null;
  const program = agentPrograms.find(
    (candidate) => agents[candidate].client === client,
  );
  return program
    ? { label: strings.core.unusableFix.install, href: agents[program].install }
    : null;
}

/** The account's folder is gone: adding the folder or removing the entry fixes it. */
export function homeMissing(error: unknown): boolean {
  return (
    error instanceof CoreError &&
    error.code === "account_unusable" &&
    error.payload.details.reason === "home_missing"
  );
}
