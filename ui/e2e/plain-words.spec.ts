// ADE-549: the menu of an agent's tab names its two settings of permissions
// apart, and a short tab of the project keeps its name in the middle. The core
// is the bridge of `control-core.ts`: no real core, client or account.
import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import { addControlCore, teamId, workerTerminal } from "./support/control-core";

const labels = {
  ru: {
    more: "Ещё действия",
    computer: "Доступ к компьютеру",
    product: "Права в adehq",
    former: ["Права", "Изменить права роли"],
    tabs: "Разделы проекта",
  },
  en: {
    more: "More actions",
    computer: "Access to this computer",
    product: "Permissions in adehq",
    former: ["Permissions", "Change role permissions"],
    tabs: "Project tabs",
  },
} as const;

async function open(page: Page, language: keyof typeof labels, path: string) {
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
  });
  await page.goto(path);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1440],
  ["en", 390],
] as const)
  test(`the menu tells the two permissions apart, ${language}-${String(width)}`, async ({
    page,
  }, info) => {
    const text = labels[language];
    const frame = async (name: string) => {
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `ade-549-${name}-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
      });
    };
    await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
    await open(
      page,
      language,
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    const header = page.locator(".project-terminals .role-tab-header");
    await header.getByRole("button", { name: text.more, exact: true }).click();
    const menu = header.getByRole("group", { name: text.more, exact: true });
    const item = (name: string) =>
      menu.getByRole("button", { name, exact: true });
    await expect(item(text.computer)).toHaveCount(1);
    await expect(item(text.product)).toHaveCount(1);
    for (const name of text.former) await expect(item(name)).toHaveCount(0);
    await item(text.product).scrollIntoViewIfNeeded();
    await frame("menu");

    await item(text.product).click();
    await expect(
      header.getByRole("form", { name: text.product, exact: true }),
    ).toBeVisible();
    await frame("menu-product");
  });

for (const [language, width] of [
  ["ru", 390],
  ["ru", 1024],
  ["ru", 1440],
  ["en", 1024],
] as const)
  test(`each tab of the project has its name in the middle, ${language}-${String(width)}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await open(page, language, `/?project=${teamId}`);
    const tabs = page.getByRole("tablist", { name: labels[language].tabs });
    await expect(
      tabs.getByRole("tab", { name: "CI", exact: true }),
    ).toHaveCount(1);
    const aside = await tabs.locator(".project-tab").evaluateAll((items) =>
      items.flatMap((item) => {
        // The letters themselves: a box around them can be wider.
        const letters: DOMRect[] = [];
        const walker = document.createTreeWalker(item, NodeFilter.SHOW_TEXT);
        while (walker.nextNode()) {
          const range = document.createRange();
          range.selectNodeContents(walker.currentNode);
          letters.push(...range.getClientRects());
        }
        const drawn = (part: DOMRect) => part.width > 0 && part.height > 0;
        if (!letters.some(drawn)) return [`${item.textContent}: not drawn`];
        const icons = [...item.querySelectorAll("svg")].map((icon) =>
          icon.getBoundingClientRect(),
        );
        const inside = [...letters, ...icons].filter(drawn);
        const box = item.getBoundingClientRect();
        const left = Math.min(...inside.map((part) => part.left)) - box.left;
        const right = box.right - Math.max(...inside.map((part) => part.right));
        return Math.abs(left - right) > 1
          ? [`${item.textContent}: ${String(left)} and ${String(right)}`]
          : [];
      }),
    );
    expect(aside).toEqual([]);
    await shot(page, {
      path: info.outputPath(`ade-549-tabs-${language}-${String(width)}.png`),
      animations: "disabled",
    });
  });
