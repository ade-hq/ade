// The language a role answers in (control.md 4.1 and section 10): what a form
// sends, and the lines that say what a launch does with the saved value.
import type {
  Common_AccountClient,
  Common_AdapterBinding,
  Common_AnswerLanguage,
  Common_ControlSet,
  Common_RoleProfileInput,
} from "../ipc/wire.generated";
import { language as interfaceLanguage, strings } from "../strings";

/** `null` follows the language of the interface. */
export type RoleLanguage = Common_AnswerLanguage | null;
export const answerLanguages = [
  "ru",
  "en",
] as const satisfies readonly Common_AnswerLanguage[];

const text = strings.answerLanguage;

export function languageName(language: RoleLanguage): string {
  return language
    ? text.names[language]
    : text.inInterface[interfaceLanguage()];
}

export function speaksWithOwner(
  set: Common_ControlSet | undefined,
  dialogue: boolean,
): boolean {
  return dialogue || set === "pm" || set === "agent";
}

/** What the row shows for `client`: the person's own choice, else the saved value. */
export function shownLanguage(
  client: Common_AccountClient,
  saved: RoleLanguage,
  picked: RoleLanguage | undefined,
): RoleLanguage {
  return picked === undefined ? saved : picked;
}

/** The request's `profile`, only when the row shows another value than saved. */
export function languagePatch(
  client: Common_AccountClient,
  saved: RoleLanguage,
  picked: RoleLanguage | undefined,
): { profile?: Common_RoleProfileInput } {
  const shown = shownLanguage(client, saved, picked);
  return shown === saved ? {} : { profile: { answer_language: shown } };
}

/** The role's menu: what stands beside the saved value, if anything does. */
export function savedLanguageNote(
  agent: Pick<Common_AdapterBinding, "client" | "profile" | "notes">,
  saved: RoleLanguage,
): string | undefined {
  const asked = agent.profile?.answer_language ?? null;
  const desired = saved ?? interfaceLanguage();
  if (asked !== desired && (asked !== null || saved !== null))
    return text.nextStart;
  return agent.notes.includes("language_not_applied")
    ? text.notApplied(strings.accounts.clients[agent.client])
    : undefined;
}

/** The pack confirmation: the language the new agent will have. */
export function launchLanguageLine(
  client: Common_AccountClient,
  saved: RoleLanguage,
  patch: Common_RoleProfileInput | undefined,
): string | undefined {
  const language =
    patch?.answer_language === undefined ? saved : patch.answer_language;
  return language || patch?.answer_language === null
    ? text.willBe(languageName(language))
    : undefined;
}
