const previousCore: Failure = { code: "core_unreachable", detail: "probe", cause: "previous_core" };
for (const lang of ["ru", "en"] as const)
  for (const kind of ["plain", "own", "lights"] as const)
    for (const state of ["waiting-for-previous", "connecting", "failed"] as const)
      test(`PROBE ${state} ${lang} ${kind}`, async ({ page }, info) => {
        await page.addInitScript(
          ([locale, frame]) => {
            if (frame !== "plain")
              Reflect.set(window, "__ADE_DESKTOP__", {
                locale,
                ownFrame: true,
                trafficLights: frame === "lights",
                editorSupported: false,
              });
          },
          [lang, kind] as const,
        );
        await page.setViewportSize({ width: 1200, height: 900 });
        await open(page, {
          lang,
          mode: state === "failed" ? "refuse" : "hold",
          failure: state === "waiting-for-previous" ? previousCore : noAnswer,
        });
        await expect(page.locator(`[data-core="${state}"]`)).toBeVisible();
        for (const width of [390, ...probeWidths]) {
          await page.setViewportSize({ width, height: width === 800 ? 600 : width === 390 ? 844 : 900 });
          await page.evaluate(() => document.fonts.ready);
          await expect(page.locator(`[data-core="${state}"]`)).toBeVisible();
          await probeBar(page, `${state} ${lang} ${kind} ${width}`);
          if (state === "waiting-for-previous") {
            const wide = await page.evaluate(() => {
              const cut = (of: Element) => of.scrollWidth > of.clientWidth;
              const strip = document.querySelector('[data-core="waiting-for-previous"]');
              const box = strip?.getBoundingClientRect();
              return {
                page: cut(document.documentElement),
                bar: [...document.querySelectorAll(".topbar")].some(cut),
                strip: !strip || cut(strip) || !box || box.left < 0 || box.right > innerWidth,
                words: [
                  ...document.querySelectorAll('[data-core="waiting-for-previous"] p, .topbar-search-text'),
                ].some(cut),
              };
            });
            expect(wide).toEqual({ page: false, bar: false, strip: false, words: false });
          }
          if (state === "waiting-for-previous" && lang === "ru" && kind !== "lights")
            await page.screenshot({
              path: info.outputPath(`strip-${lang}-${kind}-waits-${width}.png`),
              animations: "disabled",
            });
        }
      });
