// What a role's client may do without asking (control.md 4.1 and section 10):
// what a form sends for the permission and the language together, and the lines
// that say what a launch does with the saved values.
import type {
  Common_AccountClient,
  Common_AdapterBinding,
  Common_RolePermission,
  Common_RoleProfileInput,
  Common_Terminal,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  languagePatch,
  launchLanguageLine,
  type RoleLanguage,
} from "./answer-language";

const text = strings.rolePermission;

/** Both values of a role's profile, as a form holds them. */
export interface RoleProfileValues {
  language: RoleLanguage;
  permission: Common_RolePermission;
}

export function permissionName(permission: Common_RolePermission): string {
  return permission === "full" ? text.full : text.asClient;
}

/** What the core gives a role it creates on `client` when the request names nothing. */
export function newRoleProfile(
  client: Common_AccountClient,
  setting: Common_RolePermission = "default",
): RoleProfileValues {
  return { language: null, permission: setting };
}

/** What the row shows for `client`, by the rule of `shownLanguage`. */
export function shownPermission(
  client: Common_AccountClient,
  saved: Common_RolePermission,
  picked: Common_RolePermission | undefined,
): Common_RolePermission {
  return picked ?? saved;
}

/** The request's `profile`: only the values whose row shows another than saved. */
export function profilePatch(
  client: Common_AccountClient,
  saved: RoleProfileValues,
  picked: Partial<RoleProfileValues>,
): { profile?: Common_RoleProfileInput } {
  const language = languagePatch(client, saved.language, picked.language);
  const permission = shownPermission(
    client,
    saved.permission,
    picked.permission,
  );
  if (permission === saved.permission) return language;
  return { profile: { ...language.profile, permission } };
}

/** What full access means for `client`, one sentence a line. */
export function fullAccessLines(
  client: Common_AccountClient,
  folderTrustOff = false,
): string[] {
  const note = text.fullNote(strings.accounts.clients[client]);
  if (client === "codex") return [note, text.codexNote];
  return client === "qwen_code" && folderTrustOff
    ? [note, text.qwenTrust]
    : [note];
}

const runs = ({ state }: Pick<Common_Terminal, "state">) =>
  state === "running" || state === "starting";

/**
 * Whether the agent has full access. A running one has what ADE recorded
 * with its launch, whatever was saved since; a stopped one what its next launch
 * will take. The record leaves the permission out when the launch passed none,
 * and a launch from before the permission could pass none, so it is never
 * unknown.
 */
export function marksFullAccess(
  terminal: Pick<Common_Terminal, "state">,
  agent: Pick<Common_AdapterBinding, "client" | "profile">,
  saved: Common_RolePermission,
): boolean {
  return (runs(terminal) ? agent.profile?.permission : saved) === "full";
}

/**
 * The header's chip: only a role that differs from the setting for new roles has
 * one, so an owner who gave every role full access sees none.
 */
export function permissionMark(
  terminal: Pick<Common_Terminal, "state">,
  agent: Pick<Common_AdapterBinding, "client" | "profile">,
  saved: Common_RolePermission,
  setting: Common_RolePermission = "default",
): string | undefined {
  const full = marksFullAccess(terminal, agent, saved);
  if (full === (setting === "full")) return undefined;
  return full ? text.full : text.chipAsClient;
}

/** The role's menu: a Qwen Code that runs with full access and may still ask. */
export function runningTrustNote(
  terminal: Pick<Common_Terminal, "state">,
  agent: Pick<Common_AdapterBinding, "client" | "profile">,
  saved: Common_RolePermission,
  folderTrustOff: boolean,
): string | undefined {
  return folderTrustOff &&
    agent.client === "qwen_code" &&
    saved === "full" &&
    runs(terminal) &&
    agent.profile?.permission === "full"
    ? text.qwenTrust
    : undefined;
}

/** The role's menu: what stands beside the saved value, if anything does. */
export function savedPermissionNote(
  agent: Pick<Common_AdapterBinding, "client" | "profile">,
  saved: RoleProfileValues,
): string | undefined {
  return (agent.profile?.permission ?? "default") === saved.permission
    ? undefined
    : text.nextStart;
}

/** The pack confirmation: the profile the new agent will have. */
export function launchProfileLines(
  client: Common_AccountClient,
  saved: RoleProfileValues,
  patch: Common_RoleProfileInput | undefined,
  showLanguage = true,
): string[] {
  const permission = patch?.permission ?? saved.permission;
  return [
    permission === "full" || patch?.permission
      ? text.willBe(permissionName(permission))
      : undefined,
    showLanguage
      ? launchLanguageLine(client, saved.language, patch)
      : undefined,
  ].filter((line) => line !== undefined);
}
