// What a page asks the core by itself (ADE-665). A refusal is kept as one, so that it is never
// taken for an empty answer.
import { notConnected } from "./start-reason";

export interface PageRead<T> {
  /** What was asked about. */
  of: string;
  /** The last answer; without one there is none, and that is not an empty one. */
  value?: T;
  /** Why the last try got no answer. */
  failed?: unknown;
}

/**
 * Asks about `of` and keeps the last answer for it. Without a connection, or when it ends before
 * the answer, what was read last stands, and the next connection asks again (ADE-658).
 */
export function createPageRead<T>() {
  let last: PageRead<T> | undefined;
  let asks = 0;
  return async (
    of: string,
    ask: (() => Promise<T>) | null | undefined,
  ): Promise<PageRead<T>> => {
    const asked = ++asks;
    const before: PageRead<T> = last?.of === of ? last : { of };
    last = before;
    if (!ask) return before;
    let read: PageRead<T>;
    try {
      read = { of, value: await ask() };
    } catch (error) {
      read = notConnected(error) ? before : { ...before, failed: error };
    }
    // An answer that a later question has overtaken is not the last one.
    if (asked === asks) last = read;
    return read;
  };
}
