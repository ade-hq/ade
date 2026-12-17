import { createSignal } from "solid-js";

/**
 * ADE-266: when this window last sent Enter to a terminal, per generation.
 * A Codex role links its session on the first message it gets, so the
 * Dialogue offers «Проверить ещё раз» only once a message went in and the
 * session still has no link a while later.
 */
const [sent, setSent] = createSignal<ReadonlyMap<string, number>>(new Map());

const key = (terminalId: string, generation: number) =>
  `${terminalId}:${generation}`;

export function noteSubmitted(terminalId: string, generation: number) {
  const next = new Map(sent());
  next.set(key(terminalId, generation), Date.now());
  setSent(next);
}

export function submittedAt(
  terminalId: string,
  generation: number,
): number | undefined {
  return sent().get(key(terminalId, generation));
}
