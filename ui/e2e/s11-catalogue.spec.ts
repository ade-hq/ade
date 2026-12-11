// ADE-101: the S11 design mock on demo data. «Настройки → Навыки и MCP», the
// project's own choices on its «Настройки» tab, and the "restart to apply"
// marks on a role's view, captured at phone and desktop widths for the owner.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { shot } from "./support/core-build";

const widths = [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
] as const;

async function open(page: Page, url: string) {
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

async function capture(
  page: Page,
  info: TestInfo,
  name: string,
  fullPage = true,
) {
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  const width = page.viewportSize()?.width ?? 0;
  await shot(page, {
    path: info.outputPath(`${info.project.name}-${width}-s11-${name}.png`),
    fullPage,
    animations: "disabled",
  });
}

/**
 * At phone width the document scrolls under the sticky app header. A
 * full-page capture after a scroll paints that header mid-page, so a phone
 * shot of a scrolled view is a viewport shot, taken with the header on top.
 */
async function headerAtTop(page: Page) {
  const top = await page
    .locator("header.app-header")
    .evaluate((element) => Math.round(element.getBoundingClientRect().top));
  expect(top).toBe(0);
}

function roster(page: Page) {
  return page
    .getByRole("tabpanel", { name: "Агенты", exact: true })
    .getByRole("list", { name: "Агенты", exact: true });
}

/** Elements wider than the window: the mock must not scroll sideways. */
function sideways(page: Page): Promise<number> {
  return page.evaluate(
    () => document.documentElement.scrollWidth - window.innerWidth,
  );
}

for (const size of widths) {
  test.describe(`S11 mock at ${size.width}`, () => {
    test.use({ viewport: size });
    const phone = size.width < 600;

    test("catalogue in «Настройки»", async ({ page }, info) => {
      await open(page, "/?section=settings&settings=catalogue");
      const section = page.locator('[data-settings="catalogue"]');
      await expect(
        section.getByRole("heading", { level: 3, name: "Навыки и MCP" }),
      ).toBeVisible();
      await expect(
        section.getByRole("heading", {
          level: 4,
          name: "Найдено на компьютере",
        }),
      ).toBeVisible();
      await expect(
        section.getByRole("switch", { name: /^figma/ }),
      ).not.toBeChecked();
      await expect(
        section.getByRole("button", { name: "Перезапустить агентов аккаунта" }),
      ).toBeVisible();
      expect(await sideways(page)).toBeLessThanOrEqual(0);
      await capture(page, info, "catalogue");
      if (!phone) {
        // The content panel scrolls inside the window here: a second shot
        // shows the MCP servers, memory and the account folders.
        await section
          .getByRole("heading", { level: 4, name: "MCP-серверы" })
          .evaluate((element) => element.scrollIntoView({ block: "start" }));
        await capture(page, info, "catalogue-2", false);
      }
    });

    test("project overrides on the project's «Настройки»", async ({
      page,
    }, info) => {
      await open(page, "/?project=demo-lotos&tab=settings");
      const block = page.getByRole("group", {
        name: "Навыки и MCP",
        exact: true,
      });
      await expect(block).toBeVisible();
      const figma = block.getByRole("group", { name: "figma в этом проекте" });
      await expect(figma.getByRole("button", { name: "Вкл" })).toHaveAttribute(
        "aria-pressed",
        "true",
      );
      await expect(
        block.getByText("Со старым набором работают: Воркер 1."),
      ).toBeVisible();
      await block.evaluate((element) =>
        element.scrollIntoView({ block: "start" }),
      );
      expect(await sideways(page)).toBeLessThanOrEqual(0);
      if (!phone) {
        await capture(page, info, "project");
        return;
      }
      // Memory and the first servers, then the rest of the block.
      await headerAtTop(page);
      await capture(page, info, "project-1", false);
      await block.evaluate((element) =>
        element.scrollIntoView({ block: "end" }),
      );
      await headerAtTop(page);
      await capture(page, info, "project-2", false);
    });

    test("restart to apply on a role's view", async ({ page }, info) => {
      await open(page, "/?project=demo-lotos");
      await page
        .getByRole("tablist", { name: "Разделы проекта", exact: true })
        .getByRole("tab", { name: "Агенты", exact: true })
        .click();
      await roster(page)
        .getByRole("button", { name: "Воркер 1", exact: true })
        .click();
      const view = page
        .getByRole("article")
        .getByRole("group", { name: "Воркер 1", exact: true });
      await expect(
        view.getByText(/^Перезапустить, чтобы применить: /),
      ).toBeVisible();
      await expect(
        view
          .getByRole("group", { name: "Управление агентом", exact: true })
          .getByRole("button", { name: "Перезапустить", exact: true }),
      ).toHaveAttribute("data-suggested", "");
      expect(await sideways(page)).toBeLessThanOrEqual(0);
      if (phone) {
        await view.evaluate((element) =>
          element.scrollIntoView({ block: "start" }),
        );
        await headerAtTop(page);
      }
      await capture(page, info, "role-restart", !phone);

      await view
        .getByRole("button", { name: "Все агенты", exact: true })
        .click();
      await roster(page)
        .getByRole("button", { name: "Воркер 2", exact: true })
        .click();
      const second = page
        .getByRole("article")
        .getByRole("group", { name: "Воркер 2", exact: true });
      await expect(
        second.getByText(/^Навыки обновлены в каталоге\. /),
      ).toBeVisible();
      if (phone) {
        await second.evaluate((element) =>
          element.scrollIntoView({ block: "start" }),
        );
        await headerAtTop(page);
      }
      await capture(page, info, "role-account", !phone);
    });
  });
}
