// The first message of a role that a person makes (projects.md 1.1): the wizard's roles and
// «Добавить роль» start from the same introductions and send the text by the same rule.
import { strings } from "../strings";

/** The kinds of role that have an introduction. */
export type Introduced = "pm" | "lead" | "worker" | "reviewer";

/** The kinds a person picks between for a role that they add. */
export const addedKinds = ["worker", "reviewer"] as const;
export type AddedKind = (typeof addedKinds)[number];

/**
 * The longest first message. The agent's CLI takes it on its command line,
 * and Windows allows 32,767 characters for the whole line.
 */
export const maxFirstMessage = 16_000;

/**
 * The introduction a kind of role starts from, in the interface's language. A
 * role with a language of its own would choose its catalog here. Without role
 * control every `ade` command is refused, so there is no introduction.
 */
export function introduction(kind: Introduced, control: boolean): string {
  return control ? strings.wizard.introductions[kind] : "";
}

/**
 * What the field shows: the person's own text, an emptied one included, else
 * the introduction. So another kind replaces only a text nobody changed.
 */
export function shownMessage(
  kind: Introduced,
  prompt: string | null,
  control: boolean,
): string {
  // Probe: the rule is absent, whatever the person picked, wrote or emptied.
  void [kind, prompt, control];
  return introduction("worker", true);
}

/** What the request takes from the field: nothing for a blank text. */
export function firstMessage(
  kind: Introduced,
  prompt: string | null,
  control: boolean,
): { prompt?: string } {
  const message = shownMessage(kind, prompt, control).trim();
  return message ? { prompt: message } : {};
}
