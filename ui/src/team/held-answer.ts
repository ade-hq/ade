// The person's answer to an agent's own question while its letters would wait
// (docs/contracts/tasks.md 3.3): what stood beside the button, and what the
// person reads once the answer is stored and waits.
import { createEffect, createSignal } from "solid-js";
import { WARNING_STANDS_MS, beginsPress, heldLine } from "../core/letters-held";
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
 * Only a line that had stood there for a moment as the press began was read: the
 * answer names it, and the core lets the answer through for that one alone.
 */
export function createHeldAnswer(tab: () => Common_Terminal | undefined) {
  const line = () => tab()?.payer_unanswered;
  const [placed, setPlaced] = createSignal(false);
  let drawn: { line: string; at: number } | undefined;
  createEffect(line, (now) => {
    drawn = now ? { line: now, at: performance.now() } : undefined;
    if (now) setPlaced(true);
  });
  const read = () =>
    drawn && performance.now() - drawn.at >= WARNING_STANDS_MS
      ? drawn.line
      : undefined;
  let before: { read?: string } | undefined;
  return {
    line,
    /** It has been there, and what stands under it keeps its place when it goes. */
    placed,
    /** Each event of the button with which a press can begin. */
    begins(event: Event) {
      if (beginsPress(event)) before = { read: read() };
    },
    /** The line that the person has read, for the answer that goes now. */
    shown(): string | undefined {
      const seen = before ? before.read : read();
      before = undefined;
      return seen === line() ? seen : undefined;
    },
  };
}

export type HeldAnswer = ReturnType<typeof createHeldAnswer>;

export function answerWaits(
  { kept, held }: AnswerWaits,
  client: Parameters<typeof heldLine>[1],
): string {
  const { answer, delivery } = strings.team.task;
  const text = answer.waits;
  if (kept === "asking") return text.and(delivery.kept[kept]);
  // Only an agent that was brought back with its window has no line on its tab
  // then: there the person's own message brings what waits (accounts.md 1.7).
  if (!held) return text.rests;
  if (held.paid_elsewhere)
    return text.payer(strings.terminal.role.lettersHeld.goOn);
  return `${text.saved} ${heldLine(held, client)}`;
}
