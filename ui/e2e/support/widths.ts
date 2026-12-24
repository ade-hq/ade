import { expect, test, type Page } from "@playwright/test";

/** The widths at which a page has failed, so that later checks leave them out. */
const failed = new WeakMap<Page, Set<number>>();

/** Less than the test has left for each width, more than one `expect` waits. */
const widthTimeout = 6_500;

const heightAt = (width: number) => (width === 390 ? 844 : 900);

/**
 * Checks one open page at several widths. A failure names its width; the other
 * widths are still checked, and the test fails at its end.
 */
export async function atEachWidth(
  page: Page,
  widths: readonly number[],
  check: (width: number) => Promise<void>,
) {
  const out = failed.get(page) ?? new Set<number>();
  failed.set(page, out);
  for (const width of widths) {
    if (out.has(width)) continue;
    try {
      await test.step(
        `at ${String(width)}px`,
        async () => {
          await page.setViewportSize({ width, height: heightAt(width) });
          // Two frames: the observers of the page answer the resize in the first.
          await page.evaluate(
            () =>
              new Promise((done) =>
                requestAnimationFrame(() => requestAnimationFrame(done)),
              ),
          );
          await check(width);
        },
        { timeout: widthTimeout },
      );
    } catch (error) {
      out.add(width);
      const { message, stack = "" } = error as Error;
      const place = /[\w-]+\.spec\.ts:\d+/.exec(stack)?.[0] ?? "";
      expect
        .soft(`${place} ${message}`, `at ${String(width)}px`)
        .toBe("no failure");
    }
  }
}
