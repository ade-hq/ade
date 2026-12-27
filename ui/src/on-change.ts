import { createEffect, createMemo } from "solid-js";

export const same = (before: unknown, after: unknown): boolean =>
  before === after ||
  (Array.isArray(before) &&
    Array.isArray(after) &&
    before.length === after.length &&
    before.every((item, index) => item === after[index]));

/**
 * An effect that runs when its value changes, and not on every new read. A list
 * of values changes when one of its items does.
 */
export function createChangeEffect<T>(
  value: () => T,
  effect: (value: T) => void | (() => void),
) {
  // Solid runs an effect whenever its first function does, with the same value
  // too; a memo compares, so the effect reads only the memo (ADE-823).
  createEffect(createMemo(value, { equals: same }), effect);
}
