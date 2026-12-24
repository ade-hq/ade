import { flush } from "solid-js";
import { expect, test } from "vitest";
import type { Common_TaskMail } from "../ipc/wire.generated";
import type { AnswerKept } from "../team/team-source";
import { createAnswerDrafts } from "./answer-drafts";

const question = { id: "q1", text: "Which one?" } as Common_TaskMail;

test("a draft has its question from the first letter, before any list of the window was read", () => {
  const drafts = createAnswerDrafts();
  const write = (text: string, mail?: Common_TaskMail) => {
    drafts.write("q1", text, () => mail);
    flush();
  };

  write("T", question);
  expect([drafts.text("q1"), drafts.has("q1")]).toEqual(["T", true]);
  expect(drafts.mail("q1")).toBe(question);

  // Closed since then: where it was read has it no longer, the draft does.
  write("The second one.");
  expect(drafts.mails()).toEqual([question]);
  expect(drafts.text("q1")).toBe("The second one.");

  // Blank text is no draft.
  write("  \n", question);
  expect([drafts.text("q1"), drafts.has("q1")]).toEqual(["", false]);
  expect(drafts.mails()).toEqual([]);
});

/** A draft and a core that answers when the case says so. */
function sendingCase() {
  const drafts = createAnswerDrafts();
  const sent: string[] = [];
  let answer = (_kept: AnswerKept | null) => {};
  let refuse = (_cause: Error) => {};
  const type = (text: string) => {
    drafts.write("q1", text, () => question);
    flush();
  };
  const send = () =>
    drafts.send("q1", drafts.text("q1"), (body) => {
      sent.push(body);
      return new Promise((resolve, reject) => {
        answer = resolve;
        refuse = reject;
      });
    });
  return {
    drafts,
    sent,
    type,
    send,
    answer: (kept: AnswerKept | null) => answer(kept),
    refuse: (cause: Error) => refuse(cause),
  };
}

test("an answer on its way goes once, whichever field asks", async () => {
  const { drafts, sent, type, send, answer } = sendingCase();
  type(" The second one. ");
  const first = send();
  // At once, before the window has drawn anything.
  expect(await send()).toBeNull();
  flush();
  expect(drafts.sending("q1")).toBe(true);
  expect(await send()).toBeNull();
  expect(sent).toEqual(["The second one."]);

  answer("sent");
  expect(await first).toBe("sent");
  flush();
  expect([drafts.sending("q1"), drafts.has("q1")]).toEqual([false, false]);
});

test("the end of a send takes only the text that was sent", async () => {
  const { drafts, sent, type, send, answer } = sendingCase();
  type("The second one.");
  const first = send();
  type("The second one, not the first.");
  answer("sent");
  await first;
  flush();
  expect(drafts.text("q1")).toBe("The second one, not the first.");
  expect(drafts.mail("q1")).toBe(question);

  // And that one can go now.
  const next = send();
  answer("noted");
  expect(await next).toBe("noted");
  expect(sent).toHaveLength(2);
  expect(drafts.text("q1")).toBe("");
});

test("a refused answer keeps its text and says why, until it is sent again", async () => {
  const { drafts, type, send, answer, refuse } = sendingCase();
  const cause = new Error("unavailable");
  type("The second one.");
  const first = send();
  refuse(cause);
  expect(await first).toBeNull();
  flush();
  expect(drafts.failure("q1")?.cause).toBe(cause);
  expect([drafts.text("q1"), drafts.sending("q1")]).toEqual([
    "The second one.",
    false,
  ]);

  const again = send();
  flush();
  expect(drafts.failure("q1")).toBeUndefined();
  // Nothing was sent, so the text stays.
  answer(null);
  expect(await again).toBeNull();
  expect(drafts.text("q1")).toBe("The second one.");

  // Emptied, the field says nothing of an earlier refusal.
  const last = send();
  refuse(cause);
  await last;
  type("");
  expect(drafts.failure("q1")).toBeUndefined();
});
