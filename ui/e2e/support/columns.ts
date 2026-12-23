import { expect, type Page } from "@playwright/test";

/** Below this width the window shows one view at a time. */
const SIDE_BY_SIDE = 704;
/** From this width the sections have a column of their own. */
const SECTIONS_COLUMN = 1200;

/** The page and each of its columns that can be moved sideways. */
function movedSideways(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const root = document.documentElement;
    const found =
      root.scrollWidth > window.innerWidth
        ? [`page ${root.scrollWidth} > ${window.innerWidth}`]
        : [];
    // The window clips what runs past it, so each column answers for itself.
    for (const column of document.querySelectorAll(
      ".shell, .rail, .pane, .project-body",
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
 * below it, at 1024 px too, the menu button stands for them. Nothing scrolls
 * sideways. A phone shows one view at a time, and its cases check that
 * themselves.
 */
export async function expectColumns(page: Page) {
  const width = page.viewportSize()!.width;
  if (width < SIDE_BY_SIDE) return;
  const column = width >= SECTIONS_COLUMN;
  await expect(page.locator(".workspace > .sections")).toBeVisible({
    visible: column,
  });
  await expect(page.locator(".topbar-menu")).toBeVisible({ visible: !column });
  await expect
    .poll(() => movedSideways(page), { message: "nothing scrolls sideways" })
    .toEqual([]);
}
