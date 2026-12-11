import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";

for (const width of [390, 1440]) {
  const phone = width === 390;

  test.describe(`Switching projects at ${width}px`, () => {
    test.use({ viewport: { width, height: 640 }, isMobile: phone });

    test("returning to a project restores its tab, scroll and unsent draft", async ({
      page,
    }, info) => {
      await page.goto("/");
      const projectLink = (name: string) =>
        page.getByRole("list", { name: "Список проектов" }).getByRole("link", {
          name,
          exact: true,
        });
      const tabBar = page.getByRole("tablist", { name: "Разделы проекта" });
      const agents = tabBar.getByRole("tab", { name: "Агенты", exact: true });
      const overview = tabBar.getByRole("tab", { name: "Обзор", exact: true });
      const draft = page
        .getByRole("tabpanel", { name: "Диалог", exact: true })
        .getByRole("textbox");
      const switchProject = async (name: string) => {
        if (phone) await page.goBack();
        await projectLink(name).click();
      };

      await projectLink("Лотос").click();
      await agents.click();
      await page
        .getByRole("list", { name: "Агенты", exact: true })
        .getByRole("button", { name: "Воркер 1", exact: true })
        .click();
      await page.getByRole("tab", { name: "Диалог", exact: true }).click();
      await draft.fill("Черновик для Лотоса");

      // ADE-73 review B3: on a wide window the project's body scrolls under
      // its header and tabs.
      const scroller = phone ? "html" : ".project-body";
      const scroll = page.locator(scroller);
      const top = () => scroll.evaluate((element) => element.scrollTop);
      await scroll.evaluate((element) => {
        element.scrollTop = element.scrollHeight;
      });
      const before = await top();
      expect(
        before,
        "the agent view is scrolled before leaving",
      ).toBeGreaterThan(0);

      await switchProject("Гранит");
      await expect(
        page.getByRole("heading", { name: "Гранит", exact: true, level: 2 }),
      ).toBeVisible();
      await overview.click();
      await expect(overview).toHaveAttribute("aria-selected", "true");
      await switchProject("Лотос");

      await expect(
        agents,
        "Лотос still has its Agents tab selected",
      ).toHaveAttribute("aria-selected", "true");
      await expect(page).toHaveURL(/[?&]tab=agents(&|$)/);
      await expect(draft).toHaveValue("Черновик для Лотоса");
      await expect.poll(top).toBe(before);
      await shot(page, { path: info.outputPath("restored-project.png") });
    });
  });
}
