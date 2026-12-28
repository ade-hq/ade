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
import type { LineView } from "./line-view";

/** A finger's click can come this long after the finger is lifted (shell/press.ts). */
const CLICK_WAIT_MS = 400;

/** An answer that is stored and has not gone to the agent. */
export interface AnswerWaits {
  kept: Common_TaskMailKept;
  held?: Common_LettersHeld;
}

/**
 * Only a line that had been on the screen for a moment as the press began, all of
 * it, was read: the answer names it, and the core lets the answer through for that
 * one alone. After any other press the answer is stored and waits.
 */
export function createHeldAnswer(tab: () => Common_Terminal | undefined) {
  const line = () => tab()?.payer_unanswered;
  const [placed, setPlaced] = createSignal(false);
  let drawn: { line: string; at: number } | undefined;
  createEffect(line, (now) => {
    drawn = now ? { line: now, at: performance.now() } : undefined;
    if (now) setPlaced(true);
  });
  let view: LineView | undefined;
  const read = () => {
    const seen = view?.since();
    if (!drawn || seen === undefined) return undefined;
    return performance.now() - Math.max(drawn.at, seen) >= WARNING_STANDS_MS
      ? drawn.line
      : undefined;
  };
  /** The press that goes on, with what had been read as it began. */
  let press: { read?: string } | undefined;
  let over: ReturnType<typeof setTimeout> | undefined;
  const drops = () => {
    clearTimeout(over);
    over = undefined;
    // It is gone, and a click that still comes of that press names nothing.
    if (press) press = {};
  };
  const begins = (event: Event) => {
    if (!beginsPress(event)) return;
    drops();
    press = { read: read() };
  };
  const lifts = (event: Event) => {
    if (!beginsPress(event)) return;
    clearTimeout(over);
    // A key presses the button as it comes up.
    over = setTimeout(drops, event.type === "keyup" ? 0 : CLICK_WAIT_MS);
  };
  const leaves = () => {
    // A finger that is lifted leaves too, and its click is still to come.
    if (over === undefined) drops();
  };
  const ifStill = (seen: string | undefined) =>
    seen === line() ? seen : undefined;
  return {
    line,
    /** It has been there, and what stands under it keeps its place when it goes. */
    placed,
    /** What the page has of it on the screen, while it has a place there. */
    watched(by: LineView | undefined) {
      view = by;
    },
    /** Each event of the button with which a press can begin. */
    begins,
    /** The button that sends the answer. What was read belongs to one press of it. */
    pressedBy(button: Pick<EventTarget, "addEventListener">) {
      const on = (types: string[], hears: (event: Event) => void) => {
        for (const type of types) button.addEventListener(type, hears);
      };
      on(["pointerdown", "keydown"], begins);
      on(["pointerup", "keyup"], lifts);
      on(["pointerleave"], leaves);
      on(["pointercancel", "blur"], drops);
    },
    /** The line that the person has read, for the answer that this press of the button sends. */
    shown(): string | undefined {
      const seen = press ? press.read : read();
      drops();
      press = undefined;
      return ifStill(seen);
    },
    /** The same for a shortcut of the field, which is no press of the button. */
    seen: () => ifStill(read()),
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
