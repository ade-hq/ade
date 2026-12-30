import {
  expect,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { expectColumns } from "./columns";
import { shot } from "./core-build";

export const memoryCaptureWidths = [390, 800, 1200] as const;
export const memoryCaptureLocales = ["ru"] as const;
export type MemoryCaptureLocale = (typeof memoryCaptureLocales)[number];

export async function captureMemory(
  page: Page,
  info: TestInfo,
  name: string,
  locale: MemoryCaptureLocale,
  region: Locator,
  anchor: Locator = region,
) {
  if (
    ![
      "role-memory-refused",
      "added-memory-offer",
      "create-memory-default-on",
    ].includes(name)
  )
    return;
  const width = page.viewportSize()!.width;
  await expect(page.locator("html")).toHaveAttribute("lang", locale);
  await page.evaluate(() => document.fonts.ready);
  await anchor.scrollIntoViewIfNeeded();
  await expect(anchor).toBeInViewport();
  await expectColumns(page);
  if (width >= 1024) {
    await expect(page.locator(".shell > .rail")).toBeInViewport();
  }
  const overflow = await page.evaluate(() => {
    const elements = document.querySelectorAll(
      "html, .workspace, .shell, .rail, .pane, .project-body, " +
        ".core-dialog[open], .role-tab-menu:not([hidden]), .role-options-popover",
    );
    return [...elements]
      .filter(
        (element) =>
          element.clientWidth > 0 &&
          element.scrollWidth > element.clientWidth + 1,
      )
      .map((element) => element.className || element.tagName);
  });
  expect.soft(overflow, name + " horizontal overflow").toEqual([]);
  const splitWords = await region.evaluate((element) => {
    const words: string[] = [];
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    while (walker.nextNode()) {
      const node = walker.currentNode;
      if (node.parentElement?.closest('[translate="no"], [aria-hidden="true"]'))
        continue;
      for (const word of (node.textContent ?? "").matchAll(/\p{L}{2,}/gu)) {
        range.setStart(node, word.index);
        range.setEnd(node, word.index + word[0].length);
        const lines = new Set(
          [...range.getClientRects()].map((rect) => Math.round(rect.top)),
        );
        if (lines.size > 1) words.push(word[0]);
      }
    }
    return words;
  });
  expect.soft(splitWords, name + " words split across lines").toEqual([]);
  await shot(page, {
    path: info.outputPath(`ade-1058-${name}-${locale}-${width}.png`),
    animations: "disabled",
  });
}
