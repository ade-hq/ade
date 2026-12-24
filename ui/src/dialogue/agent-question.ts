// The questions of Claude Code's AskUserQuestion and the person's answers. The
// core reads the same input by the same rules and writes the labels itself, so
// the page sends only which choices were made (adapters.md 13.6).
import type { Args } from "../ipc/wire";

type Allow = Extract<Args<"dialogue.turn">["action"], { kind: "allow" }>;
export type ManagedAnswer = NonNullable<Allow["answers"]>[number];

export const OWN_ANSWER_CHARS = 4096;

export type AgentQuestion = {
  header: string;
  text: string;
  several: boolean;
  options: readonly { label: string; description: string; preview: string }[];
};

/** An answer as far as it is given; `own` keeps its words while it is off. */
export type AnswerDraft = {
  choices: readonly number[];
  ownChosen: boolean;
  own: string;
};
export const noAnswer: AnswerDraft = { choices: [], ownChosen: false, own: "" };

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const words = (value: unknown) => (typeof value === "string" ? value : "");

/** The questions, or null where the input is not what the tool describes. */
export function agentQuestions(input: string): AgentQuestion[] | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(input);
  } catch {
    return null;
  }
  if (!isObject(parsed) || !Array.isArray(parsed.questions)) return null;
  const questions: AgentQuestion[] = [];
  for (const question of parsed.questions as unknown[]) {
    if (!isObject(question) || !Array.isArray(question.options)) return null;
    const text = words(question.question);
    if (!text.trim() || questions.some((other) => other.text === text))
      return null;
    const options = (question.options as unknown[]).map((option) => ({
      label: isObject(option) ? words(option.label) : "",
      description: isObject(option) ? words(option.description) : "",
      preview: isObject(option) ? words(option.preview) : "",
    }));
    if (options.some(({ label }) => !label.trim())) return null;
    questions.push({
      header: words(question.header),
      text,
      several: question.multiSelect === true,
      options,
    });
  }
  return questions.length > 0 ? questions : null;
}

/** The person has begun an answer: a choice, or words of their own. */
export const isBegun = ({ choices, ownChosen, own }: AnswerDraft) =>
  choices.length > 0 || ownChosen || own !== "";

/** The answer after a press on a choice, or on the own answer (`null`). */
export function choose(
  several: boolean,
  draft: AnswerDraft,
  choice: number | null,
): AnswerDraft {
  if (!several)
    return {
      ...draft,
      choices: choice === null ? [] : [choice],
      ownChosen: choice === null,
    };
  if (choice === null) return { ...draft, ownChosen: !draft.ownChosen };
  return {
    ...draft,
    choices: draft.choices.includes(choice)
      ? draft.choices.filter((item) => item !== choice)
      : [...draft.choices, choice].sort((a, b) => a - b),
  };
}

/** An own answer that was chosen and left empty is no answer yet. */
export const isAnswered = ({ choices, ownChosen, own }: AnswerDraft) =>
  ownChosen ? own.trim() !== "" : choices.length > 0;

export const sentAnswers = (drafts: readonly AnswerDraft[]): ManagedAnswer[] =>
  drafts.map(({ choices, ownChosen, own }) => ({
    choices: [...choices],
    ...(ownChosen ? { own: own.trim() } : {}),
  }));
