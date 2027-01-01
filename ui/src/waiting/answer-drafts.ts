// The answers being written and sent, by question, in this window's memory
// only. They outlive the field: a list that is read again, a newer question or
// another page never takes away what the person has typed, nor lets it be sent
// twice (docs/contracts/tasks.md 9.2).
import { createSignal } from "solid-js";
import type { Common_TaskMail } from "../ipc/wire.generated";
import type { AnswerKept } from "../team/team-source";

/** An answer on its way, or why the last one did not go. */
type Send =
  { state: "sending"; note: boolean } | { state: "failed"; cause: unknown };

export function createAnswerDrafts() {
  const drafts = new Map<string, { text: string; mail?: Common_TaskMail }>();
  const [mails, setMails] = createSignal<
    ReadonlyMap<string, Common_TaskMail | undefined>
  >(new Map());
  // A signal shows a change only later, and a second press may come before.
  const sends = new Map<string, Send>();
  const [shownSends, showSends] = createSignal<ReadonlyMap<string, Send>>(
    new Map(),
  );
  const setSend = (id: string, send?: Send) => {
    if (send) sends.set(id, send);
    else if (!sends.delete(id)) return;
    showSends(new Map(sends));
  };
  const text = (id: string) => drafts.get(id)?.text ?? "";
  /**
   * Blank text is no draft, as it is no answer. `question` gives the question
   * from where the person reads it: the window's own list may not be read yet.
   */
  const write = (
    id: string,
    typed: string,
    question?: () => Common_TaskMail | undefined,
  ) => {
    const before = drafts.get(id);
    if (typed.trim()) {
      const mail = before?.mail ?? question?.();
      drafts.set(id, { text: typed, mail });
      if (before && before.mail === mail) return;
    } else {
      if (!drafts.delete(id)) return;
      // Nothing is left that the last refusal speaks of.
      if (sends.get(id)?.state === "failed") setSend(id);
    }
    setMails(new Map([...drafts].map(([key, { mail }]) => [key, mail])));
  };
  return {
    text,
    write,
    has: (id: string) => mails().has(id),
    /** The question a draft answers, as it was when the person began to type. */
    mail: (id: string) => mails().get(id),
    mails: () => [...mails().values()].filter((mail) => mail !== undefined),
    sending: (id: string) => shownSends().get(id)?.state === "sending",
    /**
     * What is on its way answers the question. It closes it, perhaps before the
     * core's reply is here, and nobody else has done so.
     */
    answering: (id: string) => {
      const send = shownSends().get(id);
      return send?.state === "sending" && !send.note;
    },
    failure: (id: string) => {
      const send = shownSends().get(id);
      return send?.state === "failed" ? send : undefined;
    },
    /**
     * Sends what was typed, one at a time for a question, whichever field asks.
     * What the person has typed since then stays. Null when nothing was sent.
     * `note`: the question was closed before.
     */
    async send(
      id: string,
      typed: string,
      run: (body: string) => Promise<AnswerKept | null | undefined>,
      note = false,
    ): Promise<AnswerKept | null> {
      const body = typed.trim();
      if (!body || sends.get(id)?.state === "sending") return null;
      setSend(id, { state: "sending", note });
      try {
        const kept = (await run(body)) ?? null;
        if (kept && text(id) === typed) write(id, "");
        setSend(id);
        return kept;
      } catch (cause) {
        setSend(id, { state: "failed", cause });
        return null;
      }
    },
  };
}
