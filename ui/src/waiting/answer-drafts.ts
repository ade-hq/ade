// The answers being written, by question, in this window's memory only. They
// outlive the field: a list that is read again, a newer question or another
// page never takes away what the person has typed (docs/contracts/tasks.md 9.2).
import { createSignal } from "solid-js";
import type { Common_TaskMail } from "../ipc/wire.generated";

/** `find` gives an open question as the core last listed it. */
export function createAnswerDrafts(
  find: (id: string) => Common_TaskMail | undefined,
) {
  const drafts = new Map<string, { text: string; mail?: Common_TaskMail }>();
  const [mails, setMails] = createSignal<
    ReadonlyMap<string, Common_TaskMail | undefined>
  >(new Map());
  return {
    text: (id: string) => drafts.get(id)?.text ?? "",
    /** Blank text is no draft, as it is no answer. */
    write(id: string, text: string) {
      const before = drafts.get(id);
      if (text.trim()) {
        const mail = before?.mail ?? find(id);
        drafts.set(id, { text, mail });
        if (before && before.mail === mail) return;
      } else if (!drafts.delete(id)) return;
      setMails(new Map([...drafts].map(([key, { mail }]) => [key, mail])));
    },
    has: (id: string) => mails().has(id),
    /** The question a draft answers, as it was when the person began to type. */
    mail: (id: string) => mails().get(id),
    mails: () => [...mails().values()].filter((mail) => mail !== undefined),
  };
}
