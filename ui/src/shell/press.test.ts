import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { requireFreshEnter } from "./press";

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

test.each(["button", "input"])("a %s drops only repeated Enter", () => {
  expect(allowed(new Element(), "Enter", true)).toBe(false);
  expect(allowed(new Element(), "Enter", false)).toBe(true);
  expect(allowed(new Element(), "ArrowDown", true)).toBe(true);
});

test("a textarea and an editable field keep repeated Enter", () => {
  expect(allowed(new TextArea(), "Enter", true)).toBe(true);
  expect(allowed(new Element(true), "Enter", true)).toBe(true);
});
