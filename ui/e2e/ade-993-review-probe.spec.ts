import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";

const grid = (page: Page) => page.locator(".ov-grid");
const limits = (page: Page) =>
  grid(page).locator('[data-block="limits"] > .ov-limits');

async function openScene(
  page: Page,
  scene: string,
  installed: boolean,
  count: number,
) {
  await page.setViewportSize({ width: 1200, height: 1300 });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "ru");
  });
  await page.goto(
    `/?project=demo-lotos&ade993_scene=${scene}${installed ? "&ade993_installed" : ""}`,
  );
  await expect(limits(page).locator(".ov-limit:visible")).toHaveCount(count);
  await expect(limits(page)).toHaveAttribute("data-folded-working-preview", "");
  await expect(grid(page).locator('[data-block="deploy"]')).toHaveCount(
    installed ? 0 : 1,
  );
  await page.evaluate(() => document.fonts.ready);
}

async function usePreviousNarrowReset(page: Page) {
  await page.evaluate(() => {
    const narrowMarker = "[data-folded-working-preview][data-spend-room=";
    const rules = [...document.styleSheets]
      .flatMap((sheet) => [...sheet.cssRules])
      .filter((rule): rule is CSSGroupingRule => "cssRules" in rule)
      .flatMap((rule) => [...rule.cssRules])
      .filter(
        (rule): rule is CSSStyleRule =>
          rule instanceof CSSStyleRule &&
          rule.selectorText.includes(narrowMarker) &&
          rule.style.getPropertyValue("--ov-limit-rows").trim() === "initial",
      );
    if (rules.length !== 1) {
      throw new Error(
        `Expected one corrected narrow reset, found ${rules.length}`,
      );
    }
    const rule = rules[0]!;
    rule.selectorText = rule.selectorText.replace(
      narrowMarker,
      "[data-spend-room=",
    );
  });
}

function cardBoxes(page: Page) {
  return grid(page).evaluate((element) => {
    const box = (node: Element) => {
      const { x, y, width, height } = node.getBoundingClientRect();
      return { x, y, width, height };
    };
    return [...element.querySelectorAll(":scope > .ov-cell")].map((cell) => {
      const card = cell.querySelector(":scope > .ov-card");
      const head = card?.querySelector(
        ":scope > .ov-head, :scope > .ov-row-head",
      );
      return {
        block: cell.getAttribute("data-block"),
        card: card ? box(card) : box(cell),
        head: head ? box(head) : null,
      };
    });
  });
}

for (const installed of [true, false]) {
  for (const [scene, count] of [
    ["three-with-idle", 3],
    ["four-alone", 4],
  ] as const) {
    const name = `${installed ? "installed" : "demo"}-${scene}`;
    test(`ADE-993 r1 default narrow boxes ${name}`, async ({ page }, info) => {
      await openScene(page, scene, installed, count);
      await expect(limits(page)).toHaveAttribute("data-spend-room", "narrow");
      await expect(grid(page)).toHaveAttribute("data-pack-spend", "");
      const fixed = await cardBoxes(page);
      await usePreviousNarrowReset(page);
      const previous = await cardBoxes(page);
      console.log("ADE993_R1_BOXES", JSON.stringify({ name, previous, fixed }));
      if (JSON.stringify(previous) !== JSON.stringify(fixed)) {
        const path = (version: string) =>
          info.outputPath(`r1-${info.project.name}-${name}-${version}.png`);
        await shot(page, { path: path("previous"), animations: "disabled" });
        await page.reload();
        await expect(limits(page).locator(".ov-limit:visible")).toHaveCount(
          count,
        );
        await page.evaluate(() => document.fonts.ready);
        await shot(page, { path: path("fixed"), animations: "disabled" });
      }
      expect(fixed).toEqual(previous);
    });
  }
}

test("ADE-993 r1 opened Worktree fits at the top of its shared track", async ({
  page,
}) => {
  await openScene(page, "three-notes", true, 3);
  const worktree = grid(page).locator('[data-block="worktree"] > .ov-card');
  const toggle = worktree.locator(".ov-disclosure-hit");
  const closedHeight = (await worktree.boundingBox())!.height;
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(worktree.locator(".ov-wt").first()).toBeVisible();
  const geometry = await worktree.evaluate((card) => {
    const head = card.querySelector(".ov-row-head")!;
    const panel = card.querySelector(".ov-row-panel")!;
    const rect = card.getBoundingClientRect();
    const css = getComputedStyle(card);
    const clip = [head, panel, ...panel.querySelectorAll(".ov-wt, a, button")]
      .filter((entry) => entry.getClientRects().length !== 0)
      .map((entry) => {
        const bounds = entry.getBoundingClientRect();
        return Math.max(
          rect.left - bounds.left,
          bounds.right - rect.right,
          rect.top - bounds.top,
          bounds.bottom - rect.bottom,
        );
      });
    return {
      height: rect.height,
      shared: css.getPropertyValue("--ov-share-align").trim(),
      topGap:
        head.getBoundingClientRect().top -
        rect.top -
        Number.parseFloat(css.paddingBlockStart) -
        Number.parseFloat(css.borderBlockStartWidth),
      overflow: Math.max(
        card.scrollHeight - card.clientHeight,
        panel.scrollHeight - panel.clientHeight,
        panel.scrollWidth - panel.clientWidth,
        ...clip,
      ),
    };
  });
  console.log(
    "ADE993_R1_WORKTREE",
    JSON.stringify({ closedHeight, ...geometry }),
  );
  expect(geometry.shared).toBe("stretch");
  expect(geometry.height).toBeGreaterThan(closedHeight);
  expect(Math.abs(geometry.topGap)).toBeLessThanOrEqual(1);
  expect(geometry.overflow).toBeLessThanOrEqual(1);
});
