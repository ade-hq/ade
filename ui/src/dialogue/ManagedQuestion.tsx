// The agent's questions with their choices, and an own answer to each: Claude
// Code leaves that choice to the program that shows the question.
import { For, Show, createUniqueId } from "solid-js";
import { strings } from "../strings";
import { KeyText } from "../team/parts";
import {
  OWN_ANSWER_CHARS,
  choose,
  noAnswer,
  type AgentQuestion,
  type AnswerDraft,
} from "./agent-question";

const text = strings.terminal.dialogue.composer;

export function ManagedQuestion(props: {
  questions: readonly AgentQuestion[];
  answers: readonly AnswerDraft[];
  disabled: boolean;
  onAnswers: (answers: AnswerDraft[]) => void;
}) {
  const group = createUniqueId();
  const answer = (at: number) => props.answers[at] ?? noAnswer;
  const change = (at: number, draft: AnswerDraft) =>
    props.onAnswers(
      props.questions.map((_, index) => (index === at ? draft : answer(index))),
    );
  return (
    <div
      class="managed-questions"
      // The dialogue's composer is a form: Enter on a choice would send its draft.
      onKeyDown={(event) => {
        if (event.key === "Enter" && event.target instanceof HTMLInputElement)
          event.preventDefault();
      }}
    >
      <For each={props.questions} keyed={false}>
        {(question, at) => {
          const kind = () => (question().several ? "checkbox" : "radio");
          return (
            <fieldset class="managed-question" disabled={props.disabled}>
              <legend>
                <Show when={question().header}>
                  {(header) => (
                    <span class="managed-question-header">
                      <KeyText text={header()} />
                    </span>
                  )}
                </Show>
                <KeyText text={question().text} />
              </legend>
              <Show when={question().several}>
                <p class="muted managed-question-hint">{text.severalChoices}</p>
              </Show>
              <For each={question().options} keyed={false}>
                {(option, index) => (
                  <>
                    <label class="managed-choice">
                      <input
                        type={kind()}
                        name={`${group}-${String(at)}`}
                        checked={answer(at).choices.includes(index)}
                        onChange={() =>
                          change(
                            at,
                            choose(question().several, answer(at), index),
                          )
                        }
                      />
                      <span>
                        <span class="managed-choice-label">
                          <KeyText text={option().label} />
                        </span>
                        <Show when={option().description}>
                          {(description) => (
                            <span class="managed-choice-detail">
                              <KeyText text={description()} />
                            </span>
                          )}
                        </Show>
                      </span>
                    </label>
                    <Show when={option().preview}>
                      {(preview) => <pre>{preview()}</pre>}
                    </Show>
                  </>
                )}
              </For>
              <label class="managed-choice">
                <input
                  type={kind()}
                  name={`${group}-${String(at)}`}
                  checked={answer(at).ownChosen}
                  onChange={() =>
                    change(at, choose(question().several, answer(at), null))
                  }
                />
                <span class="managed-choice-label">{text.ownAnswer}</span>
              </label>
              <Show when={answer(at).ownChosen}>
                <textarea
                  rows="2"
                  maxlength={OWN_ANSWER_CHARS}
                  aria-label={text.ownAnswerTo(question().text)}
                  value={answer(at).own}
                  onInput={(event) =>
                    change(at, {
                      ...answer(at),
                      own: event.currentTarget.value,
                    })
                  }
                />
              </Show>
            </fieldset>
          );
        }}
      </For>
    </div>
  );
}
