for (const state of ["other-build", "confirm", "restart-failed"] as const)
  test(`PROBE ${state}`, async ({ page }, info) => {
    await page.addInitScript(fakeDesktop, { own, old, running: 2, folders });
    await page.setViewportSize({ width: 1200, height: 900 });
    await page.goto("./");
    const notice = page.locator('[data-core="other-build"]');
    await expect(notice).toBeVisible();
    if (state !== "other-build") {
      await notice.getByRole("button", { name: "Перезапустить ядро" }).click();
      const yes = notice.getByRole("button", { name: "Да, перезапустить" });
      await expect(yes).toBeVisible();
      if (state === "restart-failed") {
        await yes.click();
        await expect(page.locator('[data-core="restart-failed"]')).toBeVisible();
      }
    }
    for (const width of probeWidths) {
      await page.setViewportSize({ width, height: width === 800 ? 600 : 900 });
      await page.evaluate(() => document.fonts.ready);
      await probeBar(page, `${state} ru plain ${width}`);
      if (width === 1200 || width === 1440)
        await page.screenshot({
          path: info.outputPath(`main-${state}-${width}.png`),
          animations: "disabled",
        });
    }
  });
