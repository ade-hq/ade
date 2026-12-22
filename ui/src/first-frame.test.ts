import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { afterFirstFrame, FRAME_WAIT_MS } from "./first-frame";

/** The page's pending frame; a hidden page never runs it. */
let frame: (() => void) | undefined;

beforeEach(() => {
  frame = undefined;
  vi.useFakeTimers();
  vi.stubGlobal("requestAnimationFrame", (callback: () => void) => {
    frame = callback;
    return 1;
  });
  vi.stubGlobal("cancelAnimationFrame", () => {
    frame = undefined;
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

test("a hidden page, which gets no frames, still runs the work once", () => {
  const work = vi.fn();
  afterFirstFrame(work);
  expect(work).not.toHaveBeenCalled();
  vi.advanceTimersByTime(FRAME_WAIT_MS);
  expect(work).toHaveBeenCalledTimes(1);
  // The window comes to the front later.
  frame?.();
  expect(work).toHaveBeenCalledTimes(1);
});

test("a shown page runs the work at its first frame and not again", () => {
  const work = vi.fn();
  afterFirstFrame(work);
  frame?.();
  expect(work).toHaveBeenCalledTimes(1);
  vi.advanceTimersByTime(FRAME_WAIT_MS * 2);
  expect(work).toHaveBeenCalledTimes(1);
});
