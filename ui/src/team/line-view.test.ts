import { afterEach, expect, test, vi } from "vitest";
import { isWhole } from "./line-view";

afterEach(() => vi.unstubAllGlobals());

/** A screen of 800 px with this line on it, and what else stands there. */
function screen(
  [top, bottom]: [number, number],
  {
    keyboard = 0,
    head = 0,
    notice,
  }: { keyboard?: number; head?: number; notice?: [number, number] } = {},
) {
  const line = {
    getBoundingClientRect: () => ({ top, bottom, left: 16, height: 40 }),
    contains: (element: unknown) => element === line,
  };
  vi.stubGlobal("window", {
    innerHeight: 800,
    visualViewport: { offsetTop: 0, height: 800 - keyboard },
  });
  vi.stubGlobal("document", {
    querySelector: () =>
      notice && {
        getBoundingClientRect: () => ({ top: notice[0], bottom: notice[1] }),
      },
    // Nothing is found past the edge of the page's own area.
    elementFromPoint: (_x: number, y: number) =>
      y < 0 || y > 800 ? null : y < head ? {} : line,
  });
  return isWhole(line as unknown as HTMLElement);
}

test("all of a line has to be on the screen, to a pixel", () => {
  expect(screen([400, 440])).toBe(true);
  expect(screen([760, 800]), "exactly at the lower edge").toBe(true);
  expect(screen([760.3, 800.3]), "a part of a pixel below").toBe(true);
  expect(screen([761.5, 801.5]), "more than that").toBe(false);
  expect(screen([-0.3, 39.7]), "a part of a pixel above").toBe(true);
  expect(screen([-1.5, 38.5]), "more than that").toBe(false);
});

test("what stands before a line hides it", () => {
  expect(screen([400, 440], { keyboard: 300 })).toBe(true);
  expect(screen([480, 520], { keyboard: 300 }), "the keyboard").toBe(false);
  expect(screen([50, 90], { head: 60 }), "the head of the page").toBe(false);
  expect(screen([60, 100], { head: 60 }), "right under the head").toBe(true);
  expect(screen([740, 780], { notice: [750, 790] }), "a message").toBe(false);
  expect(screen([700, 740], { notice: [750, 790] }), "above it").toBe(true);
});
