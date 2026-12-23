import { expect, type Page } from "@playwright/test";

/** Below this width the window shows one view at a time. */
const SIDE_BY_SIDE = 704;
/** From this width the sections have a column of their own. */
const SECTIONS_COLUMN = 1200;

/** The page, the window and each of its columns that can be moved sideways. */
function movedSideways(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const root = document.documentElement;
    const found =
      root.scrollWidth > root.clientWidth
        ? [`page ${root.scrollWidth} > ${root.clientWidth}`]
        : [];
    // The window clips what runs past it, so it and each column answer for
    // themselves.
    for (const column of document.querySelectorAll(
      ".workspace, .shell, .rail, .pane, .project-body",
    ))
      if (column.scrollWidth > column.clientWidth + 1)
        found.push(
          `${column.className} ${column.scrollWidth} > ${column.clientWidth}`,
        );
    return found;
  });
}

/**
 * ADE-520: the window's columns as the product draws them at the page's own
 * width, with no style of the test. The sections have a column from 1200 px;
 * below it, at 1024 px too, the menu button stands for them. The one that
 * stands is in view, and nothing scrolls sideways. A phone shows one view at a
 * time, and its cases check that themselves.
 */
export async function expectColumns(page: Page) {
  const width = page.viewportSize()!.width;
  if (width < SIDE_BY_SIDE) return;
  const sections = page.locator(".workspace > .sections");
  const menu = page.locator(".topbar-menu");
  const [shown, absent] =
    width >= SECTIONS_COLUMN ? [sections, menu] : [menu, sections];
  await expect(shown).toBeVisible();
  await expect(shown).toBeInViewport();
  await expect(absent).toBeHidden();
  await expect
    .poll(() => movedSideways(page), { message: "nothing scrolls sideways" })
    .toEqual([]);
}
