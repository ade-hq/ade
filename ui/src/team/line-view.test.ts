import { afterEach, expect, test, vi } from "vitest";
import { isWhole, watchLine } from "./line-view";

afterEach(() => vi.unstubAllGlobals());

/** A screen of 390 by 800 px with this line on it, and what else stands there. */
function screen(
  [top, bottom]: [number, number],
  {
    keyboard = 0,
    head = 0,
    notice,
    across: [left, right] = [16, 374],
    zoom = 1,
    from = 0,
    over,
    down = [0, 800],
  }: {
    keyboard?: number;
    head?: number;
    notice?: [number, number];
    across?: [number, number];
    /** The page is zoomed in, and the screen shows it from here on across. */
    zoom?: number;
    from?: number;
    /** Something else stands there, from here to there across. */
    over?: [number, number];
    /** The same, from the top of the screen. */
    down?: [number, number];
  } = {},
) {
  const line = {
    getBoundingClientRect: () => ({
      top,
      bottom,
      left,
      right,
      height: 40,
      width: right - left,
    }),
    contains: (element: unknown) => element === line,
  };
  vi.stubGlobal("window", {
    innerHeight: 800,
    innerWidth: 390,
    visualViewport: {
      offsetTop: 0,
      height: (800 - keyboard) / zoom,
      offsetLeft: from,
      width: 390 / zoom,
    },
  });
  vi.stubGlobal("document", {
    querySelector: () =>
      notice && {
        getBoundingClientRect: () => ({ top: notice[0], bottom: notice[1] }),
      },
    // Nothing is found past the edge of the page's own area.
    elementFromPoint: (x: number, y: number) =>
      x < 0 || x > 390 || y < 0 || y > 800
        ? null
        : y < head ||
            (over &&
              x >= over[0] &&
              x <= over[1] &&
              y >= down[0] &&
              y <= down[1])
          ? {}
          : line,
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

test("a line that goes past a side of the screen is not whole, at any zoom", () => {
  expect(screen([400, 440], { across: [40, 398] }), "right").toBe(false);
  expect(screen([400, 440], { across: [-12, 346] }), "left").toBe(false);
  expect(screen([400, 440], { across: [32.4, 390.4] }), "a part").toBe(true);
  const zoomed = { zoom: 1.5, across: [16, 270] as [number, number] };
  expect(screen([400, 440], zoomed), "its right end").toBe(false);
  expect(screen([400, 440], { ...zoomed, from: 12 }), "all of it").toBe(true);
  expect(screen([400, 440], { ...zoomed, from: 30 }), "its left end").toBe(
    false,
  );
});

test("what stands before one end or the middle of a line hides it", () => {
  expect(screen([400, 440], { over: [350, 390] }), "right").toBe(false);
  expect(screen([400, 440], { over: [0, 40] }), "left").toBe(false);
  expect(screen([400, 440], { over: [150, 240] }), "middle").toBe(false);
  // Both edges of the line are free, and its words are not.
  expect(
    screen([400, 440], { over: [0, 390], down: [412, 428] }),
    "a strip",
  ).toBe(false);
});

test("the time of a line begins anew once it was covered or the page hidden", () => {
  vi.useFakeTimers();
  let covered = false;
  const line = {
    getBoundingClientRect: () => ({
      top: 400,
      bottom: 440,
      left: 16,
      right: 374,
      height: 40,
      width: 358,
    }),
    contains: (element: unknown) => element === line,
  };
  const page = Object.assign(new EventTarget(), {
    visibilityState: "visible",
    querySelector: () => null,
    elementFromPoint: () => (covered ? {} : line),
  });
  vi.stubGlobal("window", { innerHeight: 800, innerWidth: 390 });
  vi.stubGlobal("document", page);
  const view = watchLine(line as unknown as HTMLElement);
  const stood = () => performance.now() - view.since()!;
  try {
    vi.advanceTimersByTime(700);
    expect(stood(), "the scene").toBe(700);
    covered = true;
    vi.advanceTimersByTime(100);
    covered = false;
    vi.advanceTimersByTime(300);
    expect(stood(), "since it was covered").toBeLessThanOrEqual(300);
    vi.advanceTimersByTime(700);
    // Hidden and back between two looks.
    for (const state of ["hidden", "visible"]) {
      page.visibilityState = state;
      page.dispatchEvent(new Event("visibilitychange"));
    }
    vi.advanceTimersByTime(300);
    expect(stood(), "since the page was hidden").toBeLessThanOrEqual(300);
  } finally {
    view.stop();
    vi.useRealTimers();
  }
});
