// What becomes of the person's answer while the window says that it waits
// (docs/contracts/tasks.md 3.3). It belongs to the window: the card of an
// answered question goes, and another page may be open by then.
import { createEffect, createRoot, createSignal, untrack } from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Common_TaskMail, Common_Terminal } from "../ipc/wire.generated";
import { lateFor, type Notice } from "../shell/notice";
import { strings } from "../strings";
import { answerWaits, type AnswerWaits } from "./held-answer";

const isGiven = (mail: Common_TaskMail | undefined) =>
  mail?.delivery.state === "delivered" || mail?.delivery.state === "acked";

/** How long the end of the wait is said. */
const GIVEN_MS = 4000;

/**
 * Begins with the press, before the send: the letter can reach the agent before
 * the core's reply reaches the window.
 */
export function followAnswer(way: {
  client: () => CoreClient | undefined;
  /** The tab of the agent that asked. */
  tab: () => Common_Terminal | undefined;
  /** Whether this letter is the answer. */
  isIt: (mail: Common_TaskMail) => boolean;
  notice: Notice;
}) {
  const client = untrack(way.client);
  const [mail, setMail] = createSignal<Common_TaskMail>();
  let last: Common_TaskMail | undefined;
  const ends =
    client?.onEvent((event) => {
      if (!("name" in event) || event.name !== "mail.updated") return;
      const { message } = event.data;
      // An agent that has it keeps it.
      if (!way.isIt(message) || isGiven(last)) return;
      last = message;
      setMail(message);
    }) ?? (() => undefined);
  return {
    /** It has not gone, or it goes as any other. */
    ends,
    /** The core has stored it, and it waited as the reply was written. */
    waits(first: AnswerWaits) {
      const text = strings.team.task.answer.waits;
      // The reply is newer than what came before it.
      const older = last;
      const rests = first.kept !== "asking" && !first.held;
      const program = untrack(way.tab)?.agent?.client;
      let lost = false;
      const words = () => {
        const tab = way.tab();
        // The signal shows a letter only later, and the reply can be here by then.
        mail();
        const now = last;
        // What came meanwhile is not known on another connection.
        lost ||= way.client() !== client;
        if (isGiven(now)) return text.given;
        if (lost) return text.saved;
        const letter = now === older ? undefined : now;
        const kept = letter ? letter.delivery.kept : first.kept;
        if (!kept) return text.saved;
        // Held for the key's own sign-in: the words of the queue, as on the letter.
        if (kept === "key_sign_in")
          return text.and(strings.team.task.delivery.queued.waiting);
        const held =
          tab?.letters_held ?? (kept === first.kept ? first.held : undefined);
        // The letter can change before the tab does, which alone says what helps.
        return held || rests || kept === "asking"
          ? answerWaits({ kept, held }, program)
          : text.and(strings.team.task.delivery.kept[kept]);
      };
      const lasts = (now: string) =>
        now === text.given ? GIVEN_MS : undefined;
      let dispose = () => {};
      const begins = untrack(words);
      // Not inside the root, where nothing may be written to.
      const said = way.notice.say(begins, lasts(begins) ?? lateFor, () => {
        ends();
        dispose();
      });
      createRoot((end) => {
        dispose = end;
        createEffect(words, (now) => {
          if (now === text.given) ends();
          said.change(now, lasts(now));
        });
      });
    },
  };
}
