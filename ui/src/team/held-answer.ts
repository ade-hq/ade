// The person's answer to an agent's own question while its letters would wait
// (docs/contracts/tasks.md 3.3): what stood beside the button, and what the
// person reads once the answer is stored and waits.
import { beginsPress, heldLine } from "../core/letters-held";
import type {
  Common_LettersHeld,
  Common_TaskMailKept,
  Common_Terminal,
} from "../ipc/wire.generated";
import { strings } from "../strings";

/** An answer that is stored and has not gone to the agent. */
export interface AnswerWaits {
  kept: Common_TaskMailKept;
  held?: Common_LettersHeld;
}

/**
 * Only a line that stood there before the press began was read: the answer
 * names it, and the core lets the answer through for that one alone.
 */
export function createHeldAnswer(tab: () => Common_Terminal | undefined) {
  const line = () => tab()?.payer_unanswered;
  let before: { line?: string } | undefined;
  return {
    line,
    /** Each event of the button with which a press can begin. */
    begins(event: Event) {
      if (beginsPress(event)) before = { line: line() };
    },
    /** The line that the person has read, for the answer that goes now. */
    shown(): string | undefined {
      const now = line();
      const read = before ? before.line === now : true;
      before = undefined;
      return read ? now : undefined;
    },
  };
}

export function answerWaits(
  { kept, held }: AnswerWaits,
  client: Parameters<typeof heldLine>[1],
): string {
  const { answer, delivery } = strings.team.task;
  const text = answer.waits;
  // While the client is asked, and for an agent that was only brought back, the tab has no line and
  // no button of this.
  if (kept === "asking" || !held) return text.and(delivery.kept[kept]);
  if (held.paid_elsewhere)
    return text.payer(strings.terminal.role.lettersHeld.goOn);
  return `${text.saved} ${heldLine(held, client)}`;
}
