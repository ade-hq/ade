import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { requireFreshEnter, trackBlurredPress } from "./press";

class Element extends EventTarget {
  constructor(readonly isContentEditable = false) {
    super();
  }
}

class TextArea extends Element {}

beforeEach(() => {
  vi.stubGlobal("HTMLElement", Element);
  vi.stubGlobal("HTMLTextAreaElement", TextArea);
});

afterEach(() => vi.unstubAllGlobals());

function allowed(target: Element, key: string, repeat: boolean) {
  requireFreshEnter(target as unknown as HTMLElement);
  const event = new Event("keydown", { cancelable: true });
  return target.dispatchEvent(Object.assign(event, { key, repeat }));
}

test("a non-editable control drops only repeated Enter", () => {
  expect(allowed(new Element(), "Enter", true)).toBe(false);
  expect(allowed(new Element(), "Enter", false)).toBe(true);
  expect(allowed(new Element(), "ArrowDown", true)).toBe(true);
});

test("a textarea and an editable field keep repeated Enter", () => {
  expect(allowed(new TextArea(), "Enter", true)).toBe(true);
  expect(allowed(new Element(true), "Enter", true)).toBe(true);
});

test("keyup clears an unused Enter and preserves a Space click across blur", ({
  onTestFinished,
}) => {
  vi.useFakeTimers();
  onTestFinished(() => {
    vi.useRealTimers();
  });
  const view = new EventTarget();
  vi.stubGlobal("window", view);
  const blurredPress = trackBlurredPress();
  const field = new TextArea();
  const button = new Element();
  const keyboard = (
    type: "keydown" | "keyup",
    key: string,
    target: Element,
  ) => {
    const event = Object.assign(new Event(type), { key, repeat: false });
    Object.defineProperty(event, "target", { value: target });
    view.dispatchEvent(event);
  };
  const click = () =>
    view.dispatchEvent(Object.assign(new Event("click"), { detail: 0 }));

  keyboard("keydown", "Enter", field);
  keyboard("keyup", "Enter", field);
  vi.runAllTimers();
  view.dispatchEvent(new Event("blur"));
  click();
  expect(blurredPress()).toBe(false);

  keyboard("keydown", "Enter", field);
  keyboard("keyup", "Enter", field);
  keyboard("keydown", " ", button);
  view.dispatchEvent(new Event("blur"));
  vi.runAllTimers();
  keyboard("keyup", " ", button);
  click();
  expect(blurredPress()).toBe(true);
});
