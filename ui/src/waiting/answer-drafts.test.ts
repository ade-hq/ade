import { flush } from "solid-js";
import { expect, test } from "vitest";
import type { Common_TaskMail } from "../ipc/wire.generated";
import { createAnswerDrafts } from "./answer-drafts";

test("a draft keeps its text and the question as it was, and blank text is none", () => {
  const question = { id: "q1", text: "Which one?" } as Common_TaskMail;
  const listed: Common_TaskMail[] = [];
  const drafts = createAnswerDrafts((id) =>
    listed.find((mail) => mail.id === id),
  );
  const write = (text: string) => {
    drafts.write("q1", text);
    flush();
  };

  // Typed before the list was read: the text is kept, the question comes later.
  write("Th");
  expect([drafts.text("q1"), drafts.has("q1")]).toEqual(["Th", true]);
  expect(drafts.mails()).toEqual([]);
  listed.push(question);
  write("The second");
  expect(drafts.mail("q1")).toBe(question);

  // Closed: the list has it no longer, the draft still does.
  listed.pop();
  write("The second one.");
  expect(drafts.mails()).toEqual([question]);
  expect(drafts.text("q1")).toBe("The second one.");

  write("  \n");
  expect([drafts.text("q1"), drafts.has("q1")]).toEqual(["", false]);
  expect(drafts.mails()).toEqual([]);
});
