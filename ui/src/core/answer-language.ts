// The language a role answers in (control.md 4.1 and section 10): what a form
// sends, and the lines that say what a launch does with the saved value.
import type {
  Common_AccountClient,
  Common_AdapterBinding,
  Common_AnswerLanguage,
  Common_RoleProfileInput,
} from "../ipc/wire.generated";
import { strings } from "../strings";

/** `null`: as the client's own settings say. */
export type RoleLanguage = Common_AnswerLanguage | null;

const text = strings.answerLanguage;

/** OpenCode does not take a language yet; a saved one can only be cleared. */
export function takesLanguage(client: Common_AccountClient): boolean {
  return client !== "open_code2";
}

export function languageName(language: RoleLanguage): string {
  return language ? text.names[language] : text.asClient;
}

/**
 * What the row shows for `client`: the person's own choice, else the saved
 * value. A language picked before the client became OpenCode falls away there.
 */
export function shownLanguage(
  client: Common_AccountClient,
  saved: RoleLanguage,
  picked: RoleLanguage | undefined,
): RoleLanguage {
  if (picked === undefined || (picked && !takesLanguage(client))) return saved;
  return picked;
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
  if (!takesLanguage(agent.client))
    return saved ? text.openCode : text.unavailable;
  if ((agent.profile?.answer_language ?? null) !== saved) return text.nextStart;
  return saved && agent.notes.includes("language_not_applied")
    ? text.notApplied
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
  if (!takesLanguage(client)) return language ? text.openCode : undefined;
  return language || patch?.answer_language === null
    ? text.willBe(languageName(language))
    : undefined;
}
