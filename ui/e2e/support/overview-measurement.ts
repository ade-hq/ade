import type { Page } from "@playwright/test";

export async function recordOverview(
  page: Page,
  checkpoint: string,
  details?: { taskRow?: number; height?: number; x?: number; y?: number },
) {
  const snapshot = await page.evaluate((point) => {
    const bounds = (node: Element) => {
      const { x, y, width, height, bottom } = node.getBoundingClientRect();
      return { x, y, width, height, bottom };
    };
    const first = (selector: string) => {
      const node = document.querySelector(selector);
      return node ? bounds(node) : null;
    };
    const visibleBoxes = (root: ParentNode, selector: string) =>
      Array.from(root.querySelectorAll(selector))
        .filter((node) => node.getClientRects().length)
        .map((node) => ({
          text: node.textContent?.trim(),
          ...bounds(node),
        }));
    const grid = document.querySelector<HTMLElement>(".ov-grid");
    if (!grid) throw new Error("Missing project overview grid");
    const hitStack =
      point?.x !== undefined && point.y !== undefined
        ? document.elementsFromPoint(point.x, point.y).map((element) => ({
            tag: element.tagName,
            classes: element.getAttribute("class"),
            block: element.closest(".ov-cell")?.getAttribute("data-block"),
          }))
        : null;
    const boxes = Array.from(
      grid.querySelectorAll<HTMLElement>(":scope > .ov-cell"),
    ).map((cell) => ({
      block: cell.dataset.block,
      cell: bounds(cell),
      cards: Array.from(cell.children).map(bounds),
    }));
    const pane = document.querySelector(".pane");
    const limits = grid.querySelector(".ov-limits");
    const spend = grid.querySelector(".ov-spend");
    const summary = spend?.querySelector(".ov-spend-summary");
    const priceLabel =
      spend?.querySelector(".ov-price-help > span") ??
      spend?.querySelector(".ov-price-help");
    const priceWords = Array.from(priceLabel?.childNodes ?? []).find(
      (node) => node.nodeType === Node.TEXT_NODE && node.textContent?.trim(),
    );
    const priceLines = priceWords
      ? Array.from(
          (() => {
            const range = new Range();
            range.selectNodeContents(priceWords);
            return range.getClientRects();
          })(),
          ({ top, width }) => ({ top, width }),
        )
      : null;
    const focus = document.activeElement;
    return {
      url: location.search,
      viewport: { width: innerWidth, height: innerHeight },
      documentHeight: document.documentElement.scrollHeight,
      language: document.documentElement.lang,
      fonts: document.fonts.status,
      grid: bounds(grid),
      rows: getComputedStyle(grid).gridTemplateRows,
      pane: pane && {
        ...bounds(pane),
        scrollTop: pane.scrollTop,
        scrollHeight: pane.scrollHeight,
        clientHeight: pane.clientHeight,
      },
      boxes,
      limits: limits && {
        short: limits.hasAttribute("data-short-preview"),
        accounts: visibleBoxes(limits, "[data-account]").map(
          ({ text: _text, ...box }) => box,
        ),
        notes: visibleBoxes(limits, ".ov-limit-text"),
      },
      spend: spend && {
        head: first(".ov-spend .ov-row-head"),
        summary: summary && { ...bounds(summary), text: summary.textContent },
        modelLine: first(".ov-spend-model-preview"),
        panel: first(".ov-spend .ov-row-panel"),
        details: first(".ov-spend-details > summary"),
        kinds: visibleBoxes(spend, ".usage-kinds > div"),
        priceLines,
        priceIcon: first(".ov-price-help .icon"),
        fitOptions: Array.from(
          spend.querySelectorAll("[data-model-preview]"),
          (option) => ({
            label: option.getAttribute("data-model-preview"),
            width: bounds(option).width,
          }),
        ),
      },
      focus: focus && {
        tag: focus.tagName,
        classes: focus.getAttribute("class"),
        bounds: bounds(focus),
        style: getComputedStyle(focus).outlineStyle,
        offset: getComputedStyle(focus).outlineOffset,
      },
      hitStack,
      pointerTints: [
        ...grid.querySelectorAll(
          ".ov-ci .ov-disclosure-hit, .ov-deploy .ov-disclosure-hit",
        ),
      ].map((button) => ({
        block: button.closest(".ov-cell")?.getAttribute("data-block"),
        hovered: button.matches(":hover"),
        background: getComputedStyle(button).backgroundColor,
      })),
      details: point,
    };
  }, details);
  console.log("ADE-1149 " + JSON.stringify({ checkpoint, ...snapshot }));
}

export async function captureUsageGeometry(
  page: Page,
  frame: (state: string) => Promise<void>,
) {
  const card = page.locator(".ov-spend");
  const button = card.locator(".ov-disclosure-hit");
  const help = card.locator(".ov-price-help");
  const details = card.locator("summary");
  const settle = () =>
    page.evaluate(async () => {
      await document.fonts.ready;
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      );
    });
  await settle();
  await recordOverview(page, "Usage fixture closed");
  await frame("measure-closed");
  await button.focus();
  await page.keyboard.press("Enter");
  await settle();
  await recordOverview(page, "Usage fixture open");
  await help.focus();
  await page.keyboard.press("Enter");
  await details.focus();
  await page.keyboard.press("Enter");
  await settle();
  await frame("measure-open");
  await recordOverview(page, "Usage fixture open, Details focused");

  await page.keyboard.press("Space");
  await help.focus();
  await page.keyboard.press("Space");
  await button.focus();
  await page.keyboard.press("Space");
}
