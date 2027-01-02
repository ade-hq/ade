// The accounts screen's own lines for the core's refusals (accounts.md 6.4).
import { isTauri } from "@tauri-apps/api/core";
import type { ErrorTexts } from "../core/errors";
import { CoreError } from "../ipc/client";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { agentPrograms, agents } from "../terminal/agents";
import { strings } from "../strings";

const text = strings.accounts;

export function keyErrorText(
  reason: unknown,
  action: "check" | "save" | "remove",
  vendor: string,
): string {
  const key = text.keys;
  switch (reason) {
    case "rejected":
      return action === "save"
        ? key.rejected(vendor)
        : key.checkRejected(vendor);
    case "no_permission":
      return key.noPermission;
    case "vendor_silent":
      return action === "save" ? key.silent(vendor) : key.checkSilent(vendor);
    case "store_locked":
      return { check: key.notRead, save: key.notSaved, remove: key.notDeleted }[
        action
      ];
    case "store_unavailable": {
      const linux = isTauri() && /^linux/i.test(navigator.platform);
      return `${key.unavailable[action]} ${key.checkStore(linux)}`;
    }
    case "insecure_channel":
      return key.useDesktop;
    default:
      return strings.core.errors.key_unusable!;
  }
}

export function accountErrorText(
  code: Parameters<ErrorTexts>[0],
  details: Parameters<ErrorTexts>[1],
  program?: string,
): ReturnType<ErrorTexts> {
  if (details.reason === "project_threshold_settings")
    return text.limitPolicy.conflict;
  if (code === "account_unusable" && details.reason === "key_in_use") {
    const holder = details.holder;
    const others =
      typeof details.other_holders === "number" ? details.other_holders : 0;
    if (
      holder &&
      typeof holder === "object" &&
      "name" in holder &&
      typeof holder.name === "string" &&
      "kind" in holder
    ) {
      if (holder.kind === "terminal")
        return text.keys.inUseTerminal(holder.name, others);
      if (
        holder.kind === "role" &&
        "project" in holder &&
        typeof holder.project === "string"
      )
        return text.keys.inUseRole(holder.name, holder.project, others);
    }
    return text.keys.inUse;
  }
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
    return text.errors.install_running(program);
  if (code === "conflict" && details.state === "install_elevated")
    return text.errors.install_elevated;
  if (code === "conflict" && details.state === "client_installed")
    return text.errors.client_installed(program);
  const words = Object.hasOwn(text.errors, code)
    ? text.errors[code as keyof typeof text.errors]
    : undefined;
  return typeof words === "function" ? words(program) : words;
}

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
