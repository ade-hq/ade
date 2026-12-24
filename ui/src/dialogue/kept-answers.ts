// The answers to an agent's question that are not sent yet, for a page that is
// loaded again (ADE-696). They belong to one question of one tab: once the core
// asks another one there, or none, they go.
import { keepEntry, keptKeys, readKept, record } from "../core/kept-entry";
import type { Common_Terminal } from "../ipc/wire.generated";
import { isBegun, type AnswerDraft } from "./agent-question";

type Tab = Pick<Common_Terminal, "id" | "project_id">;

// A page loaded again can be a newer version: answers of another shape need a new number.
const tabKey = (tab: Tab) =>
  `ade.answers.v1.${tab.project_id ?? ""}.${tab.id}.`;

const isDraft = (value: unknown): value is AnswerDraft =>
  record(value) &&
  Array.isArray(value.choices) &&
  typeof value.ownChosen === "boolean" &&
  typeof value.own === "string";

export function keptAnswers(tab: Tab, requestId: string): AnswerDraft[] {
  const answers = readKept(tabKey(tab) + requestId)?.answers;
  return Array.isArray(answers) && answers.every(isDraft) ? answers : [];
}

export function keepAnswers(
  tab: Tab,
  requestId: string,
  answers: readonly AnswerDraft[],
) {
  keepEntry(
    tabKey(tab) + requestId,
    answers.some(isBegun) ? JSON.stringify({ answers }) : undefined,
  );
}

/** `asked` is what the core says the tab waits for now: answers to anything else go. */
export function dropAnswers(tab: Tab, asked: { request_id: string } | null) {
  for (const key of keptKeys(tabKey(tab)))
    if (key !== tabKey(tab) + (asked?.request_id ?? ""))
      keepEntry(key, undefined);
}
