import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createAnswerView } from "./parts";

/** The person's moves that the view listens for, by their names. */
let moves: Map<string, () => void>;

beforeEach(() => {
  moves = new Map();
  vi.stubGlobal(
    "requestAnimationFrame",
    vi.fn(() => 1),
  );
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  vi.stubGlobal("document", {
    addEventListener: (name: string, listener: () => void) =>
      moves.set(name, listener),
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

/** A form whose answer has a place, and how often the page went to it. */
function form(options?: Parameters<typeof createAnswerView>[2]) {
  const scrollIntoView = vi.fn();
  const made = createRoot((dispose) => {
    const [error, setError] = createSignal<string>();
    const [busy, setBusy] = createSignal(false);
    const view = createAnswerView(error, busy, options);
    view.place({ scrollIntoView } as unknown as HTMLElement);
    return { dispose, setError, setBusy, scrollIntoView, view };
  });
  flush();
  return made;
}

test("an error that nobody pressed for moves nothing", () => {
  const { dispose, setError, scrollIntoView } = form();
  setError("The first reading failed");
  flush();
  expect(scrollIntoView).not.toHaveBeenCalled();
  dispose();
});

test("the answer to a press comes into view until the next move", () => {
  const { dispose, setError, setBusy, scrollIntoView } = form();
  setBusy(true);
  flush();
  expect(scrollIntoView).not.toHaveBeenCalled();
  setError("Refused");
  setBusy(false);
  flush();
  expect(scrollIntoView).toHaveBeenCalledTimes(1);
  expect(scrollIntoView).toHaveBeenCalledWith({ block: "nearest" });
  expect(requestAnimationFrame).toHaveBeenCalledTimes(1);
  moves.get("pointerdown")?.();
  expect(cancelAnimationFrame).toHaveBeenCalledTimes(1);
  // One press has one answer: a later error is nobody's.
  setError("Something else");
  flush();
  expect(scrollIntoView).toHaveBeenCalledTimes(1);
  dispose();
});

test("a person who moved on since the press is not held at the answer", () => {
  const { dispose, setError, setBusy, scrollIntoView } = form();
  setBusy(true);
  flush();
  moves.get("wheel")?.();
  setError("Refused");
  setBusy(false);
  flush();
  // Brought there once: no frame asks again.
  expect(scrollIntoView).toHaveBeenCalledTimes(1);
  expect(requestAnimationFrame).not.toHaveBeenCalled();
  dispose();
});

test("a press whose run ended well does not take a later refusal", () => {
  const { dispose, setError, setBusy, scrollIntoView, view } = form({
    marked: true,
  });
  view.pressed("save");
  setBusy(true);
  flush();
  setBusy(false);
  flush();
  // Another control runs the same action and is refused.
  setBusy(true);
  flush();
  setError("Refused");
  setBusy(false);
  flush();
  expect(scrollIntoView).not.toHaveBeenCalled();
  expect(view.at("save")).toBe(false);
  dispose();
});
