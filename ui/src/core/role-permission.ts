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

/** OpenCode does not take full access yet; a saved one can only be cleared. */
export function takesPermission(client: Common_AccountClient): boolean {
  return client !== "open_code2";
}

export function permissionName(permission: Common_RolePermission): string {
  return permission === "full" ? text.full : text.asClient;
}

/** What the core gives a role it creates on `client` when the request names nothing. */
export function newRoleProfile(
  client: Common_AccountClient,
  setting: Common_RolePermission = "default",
): RoleProfileValues {
  return {
    language: null,
    permission: takesPermission(client) ? setting : "default",
  };
}

/** What the row shows for `client`, by the rule of `shownLanguage`. */
export function shownPermission(
  client: Common_AccountClient,
  saved: Common_RolePermission,
  picked: Common_RolePermission | undefined,
): Common_RolePermission {
  if (picked === undefined || (picked === "full" && !takesPermission(client)))
    return saved;
  return picked;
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
  if (client === "codex") return [text.fullNote, text.codexNote];
  return client === "qwen_code" && folderTrustOff
    ? [text.fullNote, text.qwenTrust]
    : [text.fullNote];
}

/** The one note on a role's saved values that OpenCode leaves out. */
export function openCodeNote({
  language,
  permission,
}: RoleProfileValues): string | undefined {
  if (permission !== "full")
    return language ? strings.answerLanguage.openCode : undefined;
  return language ? text.openCodeBoth : text.openCode;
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
  if (!takesPermission(agent.client)) return false;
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
  if (!takesPermission(agent.client)) return undefined;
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
  if (!takesPermission(agent.client))
    return saved.permission === "full" ? openCodeNote(saved) : text.unavailable;
  return (agent.profile?.permission ?? "default") === saved.permission
    ? undefined
    : text.nextStart;
}

/** The pack confirmation: the profile the new agent will have. */
export function launchProfileLines(
  client: Common_AccountClient,
  saved: RoleProfileValues,
  patch: Common_RoleProfileInput | undefined,
): string[] {
  const permission = patch?.permission ?? saved.permission;
  if (!takesPermission(client)) {
    const language =
      patch?.answer_language === undefined
        ? saved.language
        : patch.answer_language;
    return [openCodeNote({ language, permission })].filter(
      (line) => line !== undefined,
    );
  }
  return [
    permission === "full" || patch?.permission
      ? text.willBe(permissionName(permission))
      : undefined,
    launchLanguageLine(client, saved.language, patch),
  ].filter((line) => line !== undefined);
}
