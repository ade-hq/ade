// ADE-467: the questions an agent asks, and what is sent back for each kind.
import { expect, test } from "vitest";
import {
  agentQuestions,
  choose,
  isAnswered,
  noAnswer,
  sentAnswers,
} from "./agent-question";

const format = {
  question: "Which format?",
  header: "Format",
  multiSelect: false,
  options: [{ label: "Summary", description: "Short" }, { label: "Detailed" }],
};

test("the questions read with their choices, in their order", () => {
  const second = { ...format, question: "Which parts?", multiSelect: true };
  expect(
    agentQuestions(JSON.stringify({ questions: [format, second] })),
  ).toEqual(
    [
      ["Which format?", false],
      ["Which parts?", true],
    ].map(([text, several]) => ({
      header: "Format",
      text,
      several,
      options: [
        { label: "Summary", description: "Short", preview: "" },
        { label: "Detailed", description: "", preview: "" },
      ],
    })),
  );
});

test("an input the core would not read as questions gives none", () => {
  for (const questions of [
    [],
    "Which format?",
    [format, format],
    [{ ...format, question: " " }],
    [{ ...format, options: undefined }],
    [{ ...format, options: [{ description: "Short" }] }],
    [null],
  ])
    expect(agentQuestions(JSON.stringify({ questions }))).toBeNull();
  expect(agentQuestions('{"questions":[')).toBeNull();
});

test("one choice takes the place of another, and of an own answer", () => {
  const first = choose(false, noAnswer, 0);
  expect(sentAnswers([first, choose(false, first, 1)])).toEqual([
    { choices: [0] },
    { choices: [1] },
  ]);
  const own = { ...choose(false, first, null), own: " A table " };
  expect(sentAnswers([own])).toEqual([{ choices: [], own: "A table" }]);
  // The words stay for a return to them, and are not sent.
  const back = choose(false, own, 1);
  expect(back.own).toBe(" A table ");
  expect(sentAnswers([back])).toEqual([{ choices: [1] }]);
});

test("several choices and an own answer go together", () => {
  const both = [2, 0, null].reduce(
    (draft, choice) => choose(true, draft, choice),
    noAnswer,
  );
  expect(isAnswered(both)).toBe(false);
  const said = { ...both, own: "Sources" };
  expect(isAnswered(said)).toBe(true);
  expect(sentAnswers([said])).toEqual([{ choices: [0, 2], own: "Sources" }]);
  expect(choose(true, said, 2).choices).toEqual([0]);
});

test("an answer needs a choice, or words where the own answer is chosen", () => {
  expect(isAnswered(noAnswer)).toBe(false);
  expect(isAnswered(choose(false, noAnswer, 0))).toBe(true);
  const own = choose(false, noAnswer, null);
  expect(isAnswered({ ...own, own: " \n" })).toBe(false);
  expect(isAnswered({ ...own, own: "A table" })).toBe(true);
});
