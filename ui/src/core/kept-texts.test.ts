// ADE-696: what was typed and not sent yet is there when the page is loaded
// again, for the thing it belongs to only, and gone once it is sent or cancelled.
import { createRoot, flush } from "solid-js";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { noAnswer, type AnswerDraft } from "../dialogue/agent-question";
import {
  dropAnswers,
  keepAnswers,
  keptAnswers,
} from "../dialogue/kept-answers";
import { boardDraft } from "../team/board";
import {
  isChanged,
  keepNewTask,
  keptNewTask,
  newTaskWasOpen,
} from "../team/kept-task";
import { createKeptForms } from "./kept-forms";
import { createReplaceDraft } from "./start-draft";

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

test("a new task comes back to its own board until it is saved or cancelled", () => {
  const initial = boardDraft();
  const unsaved = {
    initial,
    draft: { ...initial, title: "Check the receipt", body: "The date" },
    person: "Accountant",
    sprintChosen: true,
  };
  keepNewTask("one", unsaved, true);
  expect(keptNewTask("one")).toEqual(unsaved);
  expect(newTaskWasOpen("one")).toBe(true);
  expect(keptNewTask("two")).toBeUndefined();
  expect(newTaskWasOpen("two")).toBe(false);

  // Left with «Назад»: the board is shown, and the text waits for its form.
  keepNewTask("one", unsaved, false);
  expect(newTaskWasOpen("one")).toBe(false);
  expect(keptNewTask("one")).toEqual(unsaved);

  keepNewTask("one", undefined, false);
  expect(Object.keys(stored)).toEqual([]);
});

/** One load of the project's page; its header shows the form that is open there. */
function load(form: string, session: string | null, projectId = "one") {
  const page = createRoot((leave) => {
    const draft = createReplaceDraft(projectId);
    const show = () => {
      const fields = draft.fields(() => ({
        client: "claude_code" as const,
        account: "a",
        model: "",
        effort: "",
      }));
      draft.keep(
        () => ({
          generation: Number(form.slice(form.lastIndexOf(":") + 1)),
          session,
        }),
        // The agent's note is asked for until somebody says otherwise.
        (values) => ({ ...values, note: values.note ?? true }),
      );
      return fields;
    };
    const fields = draft.isOpen(form, session) ? show() : undefined;
    return { draft, fields, leave, show };
  });
  flush();
  return page;
}

/** The person opens the form there. */
function openForm(form: string, session: string) {
  const { draft, show } = load(form, session);
  draft.open(form);
  const page = createRoot((leave) => ({ draft, leave, fields: show() }));
  flush();
  return page;
}

/** A page that went with a note in the open form of the first generation. */
function leaveNote(note: string, place = "terminals") {
  const { draft, fields, leave } = openForm(`${place}:role:1`, "s");
  fields.ownerNote[1](note);
  fields.context[1]("new");
  fields.confirm[1](false);
  draft.profile.language[1]("en");
  flush();
  leave();
}

test("the note of a handover comes back with its form, for its role and project", () => {
  leaveNote("Look at the export");
  expect(load("terminals:role:1", "s", "two").fields).toBeUndefined();
  expect(load("terminals:other:1", "s").fields).toBeUndefined();
  expect(load("overview:role:1", "s").fields).toBeUndefined();

  const { draft, fields } = load("terminals:role:1", "s");
  expect(fields?.ownerNote[0]()).toBe("Look at the export");
  expect(fields?.context[0]()).toBe("new");
  expect(fields?.confirm[0]()).toBe(false);
  expect(fields?.account[0]()).toBe("a");
  expect(draft.profile.language[0]()).toBe("en");

  // Sent or closed.
  draft.close("terminals:role:1");
  expect(Object.keys(stored)).toEqual([]);
  expect(load("terminals:role:1", "s").fields).toBeUndefined();
});

test("the note stays with an agent that an update resumed, not with another one", () => {
  leaveNote("Look at the export");
  const resumed = load("terminals:role:2", "s");
  expect(resumed.fields?.ownerNote[0]()).toBe("Look at the export");
  resumed.leave();
  leaveNote("Look at the export");
  expect(load("terminals:role:2", "new").fields).toBeUndefined();
  expect(Object.keys(stored)).toEqual([]);
});

test("the tab whose form has come back keeps it, another tab closes it", () => {
  leaveNote("Look at the export");
  const { draft, fields } = load("terminals:role:1", "s");
  expect(fields).toBeDefined();
  // The page showed another tab first, and the person chose this one.
  draft.leaveTab("role");
  expect(draft.isOpen("terminals:role:1")).toBe(true);
  draft.leaveTab("other");
  expect(draft.isOpen("terminals:role:1")).toBe(false);
  expect(Object.keys(stored)).toEqual([]);
});

test("a form opened anew starts empty and takes the place of the kept one", () => {
  leaveNote("Look at the export", "overview");
  const { draft, fields } = openForm("terminals:other:1", "t");
  expect(fields.ownerNote[0]()).toBe("");
  expect(draft.profile.language[0]()).toBeUndefined();
  expect(Object.keys(stored)).toEqual([]);
});

test("a form that was opened and stands as it opened is not stored", () => {
  const keeps = (kept: boolean) => {
    flush();
    expect(Object.keys(stored)).toHaveLength(kept ? 1 : 0);
  };
  const { draft, fields, leave } = openForm("terminals:role:1", "s");
  keeps(false);
  fields.note[1](false);
  keeps(true);
  // Set by hand now, and yet the form shows what it opened with.
  fields.note[1](true);
  keeps(false);
  draft.profile.language[1](null);
  keeps(true);
  draft.profile.language[1](undefined);
  fields.account[1]("b");
  flush();
  leave();
  // The page loaded again still knows what the form had opened with.
  const again = load("terminals:role:1", "s");
  keeps(true);
  again.fields?.account[1]("a");
  keeps(false);

  const { role } = createRoot(() => createKeptForms("one"));
  role.opened[1](true);
  keeps(false);
  role.task[1]("Check the export");
  keeps(true);
  role.task[1](null);
  keeps(false);

  const opened = boardDraft();
  expect(isChanged({ ...opened }, opened)).toBe(false);
  expect(isChanged({ ...opened, status: "in_progress" }, opened)).toBe(true);
  expect(
    isChanged(
      { ...opened, assignees: [{ kind: "person", id: "p", name: "Ann" }] },
      opened,
    ),
  ).toBe(true);
});
