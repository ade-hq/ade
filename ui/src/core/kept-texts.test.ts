// ADE-696: what was typed and not sent yet is there when the page is loaded
// again, for the thing it belongs to only, and gone once it is sent or cancelled.
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { noAnswer, type AnswerDraft } from "../dialogue/agent-question";
import {
  dropAnswers,
  keepAnswers,
  keptAnswers,
} from "../dialogue/kept-answers";

/** As the browser's: the stored keys are the object's own. */
class Stored {
  [key: string]: unknown;
  getItem(key: string) {
    return Object.hasOwn(this, key) ? this[key] : null;
  }
  setItem(key: string, value: string) {
    this[key] = value;
  }
  removeItem(key: string) {
    delete this[key];
  }
}

let stored: Stored;
beforeEach(() => {
  stored = new Stored();
  vi.stubGlobal("sessionStorage", stored);
});
afterEach(() => vi.unstubAllGlobals());

const own = (words: string): AnswerDraft => ({
  choices: [],
  ownChosen: true,
  own: words,
});

test("answers belong to one question of one tab, until the core asks another", () => {
  const tab = { id: "tab", project_id: "one" };
  const other = { id: "other", project_id: "one" };
  const answers = [own("Paylane, sandbox"), { ...noAnswer, choices: [1] }];
  keepAnswers(tab, "first", answers);
  keepAnswers(other, "second", [own("Northbank")]);

  expect(keptAnswers(tab, "first")).toEqual(answers);
  expect(keptAnswers(tab, "second")).toEqual([]);
  expect(keptAnswers(other, "first")).toEqual([]);
  expect(keptAnswers({ ...tab, project_id: "two" }, "first")).toEqual([]);

  // The same question is still open.
  dropAnswers(tab, { request_id: "first" });
  expect(keptAnswers(tab, "first")).toEqual(answers);
  // Answered or denied, here or on another device.
  dropAnswers(tab, { request_id: "third" });
  expect(keptAnswers(tab, "first")).toEqual([]);
  expect(keptAnswers(other, "second")).toEqual([own("Northbank")]);
  dropAnswers(other, null);
  expect(Object.keys(stored)).toEqual([]);
});

test("answers that were taken back keep nothing", () => {
  const tab = { id: "tab", project_id: "one" };
  keepAnswers(tab, "first", [{ ...noAnswer, choices: [0] }]);
  keepAnswers(tab, "first", [noAnswer]);
  expect(Object.keys(stored)).toEqual([]);
});

test.each([
  ["nothing that can be read", "{"],
  ["something else", "[1]"],
  ["answers of another shape", '{"answers":[{"choices":1}]}'],
])("a question starts without answers on %s", (_, saved) => {
  stored.setItem("ade.answers.v1.one.tab.first", saved);
  expect(keptAnswers({ id: "tab", project_id: "one" }, "first")).toEqual([]);
});
