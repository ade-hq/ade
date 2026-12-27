
for (const language of ["ru", "en"] as const) {
  for (const width of [390, 360]) {
    test(`the crowded ${language} agent menu scrolls at ${width} px`, async ({ page }, info) => {
      const menu = await openMenu(page, {
        language,
        width,
        longAccount: true,
        claudeKey: true,
        codexPayerUnknown: true,
        codexOverage: "possible",
      });
      const clients = menu.locator(":scope > button[aria-label]");
      const team = menu.getByRole("button", {
        name: language === "ru" ? "Собрать команду" : "Build a team",
        exact: true,
      });
      await expect(clients).toHaveCount(5);
      await expect(menu.locator(".terminal-launch-cost")).toHaveCount(4);
      await expect(menu).toBeInViewport({ ratio: 1 });
      await expect(menu).toHaveAttribute("data-more-below", "");
      await expect(menu).toHaveCSS("mask-image", /linear-gradient/);
      await expect(menu).toHaveCSS("touch-action", "pan-y");
      const size = await menu.evaluate((list) => ({
        top: list.getBoundingClientRect().top,
        tabs: list.closest("[data-project-page]")!.querySelector(".project-tabs-frame")!.getBoundingClientRect().bottom,
        minimumActionHeight: Math.min(...Array.from(list.querySelectorAll(":scope > button"), (row) => row.getBoundingClientRect().height)),
      }));
      expect(size.top).toBeGreaterThanOrEqual(size.tabs);
      expect(size.minimumActionHeight).toBeGreaterThanOrEqual(44);
      await page.screenshot({ path: info.outputPath(`agent-menu-${language}-${width}-top.png`) });

      await menu.locator(":scope > button[aria-label]:enabled").last().focus();
      await page.keyboard.press("Tab");
      await expect(team).toBeFocused();
      await expect(team).toBeInViewport({ ratio: 1 });
      await expect(menu).not.toHaveAttribute("data-more-below", "");
      expect(await menu.evaluate((list) => list.scrollTop)).toBeGreaterThan(0);
      await page.screenshot({ path: info.outputPath(`agent-menu-${language}-${width}-end.png`) });
    });
  }
}
