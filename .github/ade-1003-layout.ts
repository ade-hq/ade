
for (const language of ["ru", "en"] as const) {
  for (const width of [390, 360]) {
    for (const dense of [false, true]) {
      test(`measure agent menu ${language} ${width} ${dense ? "long and paid" : "default"}`, async ({ page }, info) => {
        const menu = await openMenu(page, {
          language,
          width,
          longAccount: dense,
          claudeKey: dense,
          codexPayerUnknown: dense,
          codexOverage: dense ? "possible" : "none",
        });
        await expect(menu.locator(":scope > button[aria-label]")).toHaveCount(5);
        await expect(menu.locator(".terminal-launch-cost")).toHaveCount(dense ? 4 : 2);
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await page.screenshot({ path: info.outputPath(`layout-${language}-${width}-${dense}.png`) });
        const measure = await menu.evaluate((element) => {
          const list = element as HTMLElement;
          const header = list.querySelector<HTMLElement>(".terminal-agent-heading")!;
          const rows = [...list.querySelectorAll<HTMLButtonElement>(":scope > button")];
          const rect = list.getBoundingClientRect();
          const tabsBottom = document.querySelector(".project-tabs-frame")!.getBoundingClientRect().bottom;
          const measure = (top: number) => {
            const border = list.offsetHeight - list.clientHeight;
            return {
              top,
              content: list.scrollHeight + border,
              available: innerHeight - 8 - top,
              missing: Math.max(0, list.scrollHeight + border - (innerHeight - 8 - top)),
              heading: header.getBoundingClientRect().height,
              rows: rows.map((row) => ({
                height: row.getBoundingClientRect().height,
                padding: getComputedStyle(row).paddingBlock,
              })),
            };
          };
          const present = measure(rect.top);
          const overflow = rows.at(-1)!.getBoundingClientRect().bottom - rect.bottom;
          for (const row of rows) {
            row.style.paddingBlock = "4px";
            row.style.minBlockSize = "44px";
          }
          header.style.paddingBlock = "2px";
          const rowSpace = measure(rect.top);
          list.style.gap = "0";
          list.style.paddingBlock = "2px";
          const menuSpace = measure(rect.top);
          const topSpace = measure(tabsBottom);
          return {
            tabsBottom,
            viewport: innerHeight,
            overflow,
            present,
            rowSpace,
            menuSpace,
            topSpace,
          };
        });
        console.log("ADE-1003 LAYOUT", JSON.stringify({ language, width, dense, ...measure }));
      });
    }
  }
}
